//! The cost of plug-in rack transport: the host callback, the shared banks, and real worker
//! processes that run the production processing loop with an empty rack, so audio passes
//! through and no plug-in runs. No audio device is opened.
//!
//! `cargo test --release -p sp-plugin-worker --bin sp-plugin-worker rack_transport -- --ignored
//! --exact transport_bench::rack_transport --nocapture`. `SP_BENCH_RACKS` and `SP_BENCH_FRAMES`
//! (comma-separated) choose the configurations, and `SP_BENCH_BLOCKS` the timed blocks of each.
//! `SP_BENCH_MODES` chooses from `no-workers`, `callback`, `pipelined` and `stages`.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    thread,
    time::Duration,
};

use sp_audio_io::{
    BlockFrames, MultiChannelDuplexF32, MultiChannelDuplexRenderer, ProductRenderer,
};
use sp_engine::{MAX_MIX_FRAMES, PreparedGraph, RackAudioSource, RealtimeRackMixer};
use sp_model::{
    ChannelLayout, Endpoint, EndpointId, GainDb, MAX_RACKS, PhysicalChannels, Rack,
    RackChannelRoute, RackId, RackTopology, Session, Source, SourceId,
};
use sp_rack_lane::RackLane;
use sp_shared_memory::{BLOCK_SLOT_COUNT, BlockRequest, SlotState};
use sp_shared_memory_os::{
    AudioThreadPolicy, MonotonicClock, RackRecoverySignal, SharedMemoryRegion,
};

use crate::{
    HeartbeatPublisher, LoadingQueue, ProductionRuntime, control_thread::control_mailbox,
    run_production_processing_thread, state_transfer::StateTransfers,
    worker_runtime::RackProcessor,
};

const SAMPLE_RATE: u32 = 48_000;
/// Device channels each way: every rack of 32 has its own stereo pair; 64 racks share them.
const CHANNELS: u16 = 64;
const WARMUP_BLOCKS: usize = 200;
const BANK: &str = "SP_BENCH_BANK";
const WORKER_ID: &str = "SP_BENCH_WORKER_ID";

/// Not a test: [`Worker::spawn`] runs this binary again with only this function.
#[test]
#[ignore = "the worker process of rack_transport"]
fn worker_process() {
    let Ok(bank) = std::env::var(BANK) else {
        return;
    };
    let worker_id = std::env::var(WORKER_ID).unwrap().parse().unwrap();
    let region = SharedMemoryRegion::open(&bank).unwrap();
    let clock = MonotonicClock::new().unwrap();
    let mut heartbeat = HeartbeatPublisher::new(clock);
    heartbeat.publish_now(&region.bank().header).unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&shutdown);
    thread::spawn(move || {
        // The host closes the pipe to end this worker.
        let _ = std::io::stdin().lock().read(&mut [0]);
        stop.store(true, Ordering::Release);
    });
    let (_pipe, endpoint) = control_mailbox();
    let (main_request, _requests) = sync_channel(1);
    let (_responses, main_response) = sync_channel(1);
    let (editor_request, _editor_requests) = sync_channel(1);
    let (_editor_responses, editor_response) = sync_channel(1);
    let (retired, _retired) = sync_channel(1);
    // The production loop becomes real-time at its first block. On a loaded machine that first
    // block can miss its deadline, which closes the rack's gate and takes it out of the
    // measurement, so start real-time. The loop's own policy then keeps or ends it.
    let mut first_block = AudioThreadPolicy::new().unwrap();
    first_block.enter(128, SAMPLE_RATE).unwrap();
    let mut runtime = Some(Box::new(ProductionRuntime {
        worker_id,
        sample_rate: SAMPLE_RATE,
        rack: RackProcessor::new(),
        chain: None,
        loaded: std::array::from_fn(|_| None),
        rack_committed: true,
        state_transfers: StateTransfers::default(),
        shutdown_requested: Arc::clone(&shutdown),
        loading_pass: Arc::default(),
    }));
    run_production_processing_thread(
        region,
        SAMPLE_RATE,
        clock,
        heartbeat,
        &mut runtime,
        endpoint,
        main_request,
        main_response,
        LoadingQueue {
            requests: editor_request,
            thread: thread::current(),
        },
        editor_response,
        &retired,
        &shutdown,
    )
    .unwrap();
}

struct Worker(Child);

impl Worker {
    fn spawn(bank: &SharedMemoryRegion, worker_id: usize) -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "transport_bench::worker_process", "--ignored"])
            .env(BANK, bank.name())
            .env(WORKER_ID, worker_id.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        while bank.bank().header.worker_heartbeat() == 0 {
            thread::sleep(Duration::from_millis(1));
        }
        Self(child)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // The worker stops when its standard input closes.
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

type LiveBanks = Vec<(
    usize,
    [SharedMemoryRegion; 2],
    usize,
    Arc<RackRecoverySignal>,
)>;

fn start_workers(racks: usize) -> (Vec<Worker>, LiveBanks) {
    (0..racks)
        .map(|rack| {
            let regions = [1, 2].map(|generation| SharedMemoryRegion::create(generation).unwrap());
            let worker = Worker::spawn(&regions[0], rack + 1);
            (
                worker,
                (rack, regions, 0, Arc::new(RackRecoverySignal::new())),
            )
        })
        .unzip()
}

fn graph(racks: usize) -> PreparedGraph {
    let mut session = Session::new();
    session.sources.push(Source {
        id: SourceId("in".into()),
        name: "In".into(),
        layout: ChannelLayout::Stereo,
    });
    session.endpoints.push(Endpoint {
        id: EndpointId("out".into()),
        name: "Out".into(),
        layout: ChannelLayout::Stereo,
    });
    for rack in 0..racks {
        let id = RackId(format!("rack-{rack}"));
        let left = u8::try_from(rack * 2 % usize::from(CHANNELS)).unwrap();
        let channels = PhysicalChannels::Stereo {
            left,
            right: left + 1,
        };
        session.rack_routes.insert(
            id.clone(),
            RackChannelRoute {
                input: Some(channels),
                output: channels,
            },
        );
        session.racks.push(Rack {
            id,
            name: "Rack".into(),
            topology: RackTopology::Serial,
            source_id: SourceId("in".into()),
            endpoint_id: EndpointId("out".into()),
            gain_db: GainDb::default(),
            muted: false,
            bypassed: false,
            slots: Vec::new(),
        });
    }
    PreparedGraph::compile(&session).unwrap()
}

/// Nanoseconds of one stage, one value per block.
#[derive(Default)]
struct Samples(Vec<u64>);

impl Samples {
    fn summary(&mut self) -> String {
        self.0.sort_unstable();
        #[allow(clippy::cast_precision_loss, reason = "block times are small")]
        let micros = |nanos: u64| nanos as f64 / 1000.0;
        let len = self.0.len();
        format!(
            "min {:>7.2}  median {:>7.2}  p99 {:>7.2} us",
            micros(self.0[0]),
            micros(self.0[len / 2]),
            micros(self.0[len * 99 / 100]),
        )
    }
}

/// Runs `block` once per block period, as a device does, on a real-time thread.
fn paced(clock: MonotonicClock, frames: usize, blocks: usize, mut block: impl FnMut(bool)) {
    let mut policy = AudioThreadPolicy::new().unwrap();
    policy
        .enter(u32::try_from(frames).unwrap(), SAMPLE_RATE)
        .unwrap();
    let period = frames as u64 * 1_000_000_000 / u64::from(SAMPLE_RATE);
    let mut next = clock.now_ticks() + period;
    for index in 0..WARMUP_BLOCKS + blocks {
        while clock.now_ticks() < next {
            thread::sleep(Duration::from_nanos(next.saturating_sub(clock.now_ticks())));
        }
        block(index >= WARMUP_BLOCKS);
        next = (next + period).max(clock.now_ticks());
    }
}

/// The whole product callback. Without `banks` it is the callback's cost without transport.
/// `pipelined` racks (Windows plug-ins) are mixed one block late, so the callback does not wait.
fn product(
    clock: MonotonicClock,
    racks: usize,
    frames: usize,
    blocks: usize,
    banks: LiveBanks,
    pipelined: bool,
) {
    let has_workers = !banks.is_empty();
    let mut renderer = if has_workers {
        ProductRenderer::with_rack_banks(graph(racks), banks).unwrap()
    } else {
        ProductRenderer::new(graph(racks))
    };
    for rack in 0..racks {
        renderer.set_rack_pipelined(rack, pipelined);
    }
    let block_frames = BlockFrames::from_u32(u32::try_from(frames).unwrap()).unwrap();
    let input = device_input(frames);
    let mut output = vec![0.0; input.len()];
    let mut times = Samples::default();
    let telemetry = renderer.telemetry();
    // Output and meters of the warm-up blocks, to compare builds bit for bit.
    let mut fingerprint = DefaultHasher::new();
    let mut gain = 0.0;
    paced(clock, frames, blocks, |timed| {
        let start = clock.now_ticks();
        let block =
            MultiChannelDuplexF32::new(&input, &mut output, CHANNELS, CHANNELS, block_frames)
                .unwrap();
        renderer.render(block);
        if timed {
            times.0.push(clock.now_ticks() - start);
            return;
        }
        for sample in &output {
            sample.to_bits().hash(&mut fingerprint);
        }
        for meter in (0..racks)
            .filter_map(|rack| telemetry.rack_output_meter(rack))
            .chain([telemetry.output_meter()])
        {
            (meter.peak.map(f32::to_bits), meter.rms.map(f32::to_bits)).hash(&mut fingerprint);
            meter.clipped.hash(&mut fingerprint);
        }
        // A new level for each block, over full scale at the end.
        gain += 0.02;
        for rack in 0..racks {
            renderer.mixer_mut().set_rack_gain(rack, gain);
        }
    });
    let misses: u64 = (0..racks)
        .map(|rack| telemetry.rack_diagnostics(rack).unwrap().deadline_misses)
        .sum();
    let name = match (has_workers, pipelined) {
        (false, _) => "no-workers",
        (true, false) => "callback",
        (true, true) => "pipelined",
    };
    println!(
        "{racks:>2} racks {frames:>3} frames  {name:<10} {}  misses {misses}  output {:016x}",
        times.summary(),
        fingerprint.finish()
    );
}

fn device_input(frames: usize) -> Vec<f32> {
    (0..frames * usize::from(CHANNELS))
        .map(|index| f32::from(u16::try_from(index * 7919 % 2001).unwrap()) / 1000.0 - 1.0)
        .map(|sample| sample * 0.5)
        .collect()
}

/// The callback's transport steps one after another, so that each can be timed. The product
/// overlaps the wait with the later racks' publications.
#[allow(
    clippy::too_many_lines,
    reason = "the timed steps of one block read clearest as one sequence"
)]
fn stages(clock: MonotonicClock, racks: usize, frames: usize, blocks: usize, banks: LiveBanks) {
    let mut lanes: Vec<Box<RackLane>> = banks
        .into_iter()
        .map(|(_, regions, active, recovery)| {
            Box::new(RackLane::from_live_regions(clock, regions, active, recovery).unwrap())
        })
        .collect();
    let mut mixer = RealtimeRackMixer::new(graph(racks));
    let mut inputs: Box<[[f32; MAX_MIX_FRAMES * 2]; MAX_RACKS]> =
        vec![[0.0; MAX_MIX_FRAMES * 2]; MAX_RACKS]
            .try_into()
            .unwrap();
    let source = device_input(frames);
    for (rack, input) in inputs.iter_mut().enumerate() {
        input[..frames * 2].copy_from_slice(&source[rack..rack + frames * 2]);
    }
    let mut output = vec![0.0; source.len()];
    let names = [
        "copy in", "publish", "wake", "wait", "collect", "mix", "w:wake", "w:run",
    ];
    let mut times: [Samples; 8] = Default::default();
    let mut index = 0;
    paced(clock, frames, blocks, |timed| {
        let mut nanos = [0; 8];
        for lane in &mut lanes {
            lane.begin_block(index);
        }
        let start = clock.now_ticks();
        for (lane, input) in lanes.iter_mut().zip(inputs.iter()) {
            lane.publish(index, None, |slot| {
                let start = clock.now_ticks();
                for frame in 0..frames {
                    slot.input_audio[0][frame] = input[frame * 2];
                    slot.input_audio[1][frame] = input[frame * 2 + 1];
                }
                nanos[0] += clock.now_ticks() - start;
                BlockRequest {
                    frame_count: u32::try_from(frames).unwrap(),
                    input_channel_count: 2,
                    output_channel_count: 2,
                    ..BlockRequest::default()
                }
            });
        }
        let published = clock.now_ticks();
        nanos[1] = published - start - nanos[0];
        for lane in &lanes {
            lane.wake();
        }
        let woken = clock.now_ticks();
        nanos[2] = woken - published;
        while !lanes.iter().all(|lane| {
            (0..BLOCK_SLOT_COUNT).all(|slot| {
                let slot = lane.banks().active_bank().bank().slot(slot).unwrap();
                matches!(
                    slot.metadata.state(),
                    Ok(SlotState::Complete | SlotState::Free)
                )
            })
        }) {
            std::hint::spin_loop();
        }
        let complete = clock.now_ticks();
        nanos[3] = complete - woken;
        for lane in &mut lanes {
            // The worker releases the slot just after it publishes the completion.
            while lane.live().is_some() {
                lane.poll(index);
            }
        }
        let collected = clock.now_ticks();
        nanos[4] = collected - complete;
        let mut sources = [RackAudioSource::None; MAX_RACKS];
        for (rack, lane) in lanes.iter().enumerate() {
            mixer.set_gate_outcome(rack, lane.outcome());
            sources[rack] = RackAudioSource::Wet(lane.wet().unwrap());
        }
        mixer
            .render_routed_block(
                &inputs,
                &sources,
                &mut output,
                usize::from(CHANNELS),
                frames,
            )
            .unwrap();
        nanos[5] = clock.now_ticks() - collected;
        for lane in &lanes {
            let timing = lane.completion_timing();
            nanos[6] += timing.worker_claimed_tick - timing.request_published_tick;
            nanos[7] += timing.completion_published_tick - timing.worker_claimed_tick;
        }
        // The worker's own times are the mean of the racks; the host's are sums over them.
        nanos[6] /= racks as u64;
        nanos[7] /= racks as u64;
        if timed {
            for (times, nanos) in times.iter_mut().zip(nanos) {
                times.0.push(nanos);
            }
        }
        index += 1;
    });
    for (name, times) in names.into_iter().zip(&mut times) {
        println!(
            "{racks:>2} racks {frames:>3} frames  {name:<10} {}",
            times.summary()
        );
    }
}

fn list(variable: &str, default: &[usize]) -> Vec<usize> {
    std::env::var(variable).map_or_else(
        |_| default.to_vec(),
        |list| list.split(',').map(|item| item.parse().unwrap()).collect(),
    )
}

#[test]
#[ignore = "benchmark: run explicitly in release"]
fn rack_transport() {
    let clock = MonotonicClock::new().unwrap();
    let blocks = list("SP_BENCH_BLOCKS", &[2000])[0];
    let modes = std::env::var("SP_BENCH_MODES")
        .unwrap_or_else(|_| "no-workers,callback,pipelined".to_owned());
    for racks in list("SP_BENCH_RACKS", &[1, 8, 32, 64]) {
        for frames in list("SP_BENCH_FRAMES", &[32, 64, 128]) {
            for mode in modes.split(',') {
                if mode == "no-workers" {
                    product(clock, racks, frames, blocks, Vec::new(), false);
                    continue;
                }
                let (workers, banks) = start_workers(racks);
                if mode == "stages" {
                    stages(clock, racks, frames, blocks, banks);
                } else {
                    product(clock, racks, frames, blocks, banks, mode == "pipelined");
                }
                drop(workers);
            }
        }
    }
}
