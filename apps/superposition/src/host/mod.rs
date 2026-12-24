//! The operator host. [`Host`] owns the session document and the plug-in runtime, applies every
//! operator action to both, and answers one transport-agnostic API, [`Host::call`], used by the
//! desktop window's IPC and by `--serve` over loopback HTTP.
//!
//! One thread owns the host ([`spawn`]). It runs [`Host::tick`] every [`TICK_INTERVAL`] and
//! serves calls in between, so engine control never runs concurrently.

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("the Superposition host needs a live audio backend (macOS or Linux)");

mod api;
mod audio;
mod edit;
mod scenes;
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
mod tunnel;
mod windows;

pub(crate) use windows::{FRAMES_WAIT, FrameResponse, WindowStream, parse_watched};

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::Value;
use sp_audio_io::{AudioEndpoint, AudioRouteConfig, ProductControl, ProductTelemetry};
use sp_midi::{
    MidiCcMonitor, MidiLearnController, MidiMappingPublisher, MidiMappingTarget, MidiPortId,
    MidiPortInfo, MidirInput,
};
use sp_model::{MAX_RACKS, ParameterId, Rack};
use sp_session::{CapturedPluginState, EditorPreviewFile, SessionController};

use crate::{
    CatalogPlugin, MirroredParameterUpdate, ProductRuntime,
    platform_audio::{PlatformAudioDevice, PlatformAudioEndpoint},
};

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
/// How often the host thread polls workers, audio, and autosave.
const TICK_INTERVAL: Duration = Duration::from_millis(25);
/// How often the callback load is sampled for readouts.
const LOAD_SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
/// Scene fade used for new scenes until a scene sets its own.
const DEFAULT_FADE_MS: u32 = 250;
/// Stack for the host thread, which owns the runtime and starts the engine.
const HOST_STACK_BYTES: usize = 64 << 20;

/// Session document, plug-in runtime, audio engine, and MIDI input of one running product.
pub(crate) struct Host {
    controller: SessionController,
    product: Result<ProductRuntime, String>,
    /// Supported catalog builds, refreshed after each scan.
    catalog: Vec<CatalogPlugin>,
    online: bool,
    /// The newest fault for the operator, until dismissed or replaced.
    fault: Option<String>,
    status: String,
    /// Bumps on every change a client can see; clients refetch `snapshot` when it moves.
    revision: u64,
    observed: api::Observed,
    current_scene: Option<usize>,
    /// Fade for new scenes, and the active scene's transition while one is active.
    fade_ms: u32,
    last_scan_unix_ms: Option<u64>,
    saved_unix_ms: Option<u64>,
    next_autosave_at: Instant,
    last_product_diagnostic: Option<String>,
    /// Latency last sent to the engine per rack; `u32::MAX` resends.
    last_rack_latency: [u32; MAX_RACKS],
    /// Newest editor picture per plug-in instance, written by an explicit save.
    previews: BTreeMap<String, EditorPreviewFile>,
    callback_load: Option<f32>,
    load_sampled_at: Instant,
    audio: PlatformAudioEndpoint,
    audio_devices: Vec<PlatformAudioDevice>,
    selected_route: Option<AudioRouteConfig>,
    buffer_frames: u32,
    sample_rate_hz: u32,
    /// After a device loss, the next time to look for the saved route and restart audio.
    reconnect_at: Option<Instant>,
    product_control: Option<ProductControl>,
    telemetry: Option<Arc<ProductTelemetry>>,
    midi_ports: Vec<MidiPortInfo>,
    selected_midi: Option<MidiPortId>,
    pending_parameter_observations: BTreeMap<(usize, usize, u32), f32>,
    midi_mapping_publisher: Option<MidiMappingPublisher>,
    midi_learn: MidiLearnController,
    midi_cc_monitor: Option<MidiCcMonitor>,
    /// MIDI Learn waits for a touched editor control, then for one CC.
    midi_learn_armed: bool,
    midi_learn_target: Option<MidiMappingTarget>,
    #[cfg(target_os = "linux")]
    tunnel: tunnel::TunnelSettings,
    /// Linux: the private display's streamed windows; `None` without an editor display.
    windows: Option<WindowStream>,
}

impl Host {
    /// Opens the host over a session and the plug-in runtime. Slots whose build is missing are
    /// rebound to an installed build of the same class, and the saved audio route is restored.
    pub(crate) fn new(
        mut controller: SessionController,
        mut product: Result<ProductRuntime, String>,
    ) -> Self {
        let settings = controller.document().model.audio_settings.clone();
        if let Ok(product) = product.as_mut() {
            if let Some(settings) = &settings {
                product.set_sample_rate(settings.sample_rate_hz);
            }
            product.rebind_session(&mut controller.document_mut().model);
        }
        let audio_devices = audio::route_devices().unwrap_or_default();
        let selected_route = settings.as_ref().map_or_else(
            || audio::default_route(&audio_devices),
            |settings| audio::saved_route(&audio_devices, settings),
        );
        let midi_ports = MidirInput::enumerate_ports().unwrap_or_default();
        let catalog = product
            .as_ref()
            .map_or_else(|_| Vec::new(), ProductRuntime::catalog_plugins);
        let status = if controller.document().model.racks.is_empty() {
            "No session yet"
        } else {
            "Session loaded"
        };
        let mut host = Self {
            catalog,
            online: false,
            fault: None,
            status: status.to_owned(),
            revision: 1,
            observed: api::Observed::default(),
            current_scene: None,
            fade_ms: DEFAULT_FADE_MS,
            last_scan_unix_ms: None,
            saved_unix_ms: None,
            next_autosave_at: Instant::now() + AUTOSAVE_INTERVAL,
            last_product_diagnostic: None,
            last_rack_latency: [u32::MAX; MAX_RACKS],
            previews: BTreeMap::new(),
            callback_load: None,
            load_sampled_at: Instant::now(),
            audio: PlatformAudioEndpoint::new(),
            audio_devices,
            selected_route,
            buffer_frames: settings
                .as_ref()
                .map_or(128, |settings| settings.buffer_frames),
            sample_rate_hz: settings
                .as_ref()
                .map_or(sp_audio_io::PRODUCT_SAMPLE_RATE_HZ, |settings| {
                    settings.sample_rate_hz
                }),
            reconnect_at: None,
            product_control: None,
            telemetry: None,
            selected_midi: midi_ports.first().map(|port| port.id.clone()),
            midi_ports,
            pending_parameter_observations: BTreeMap::new(),
            midi_mapping_publisher: None,
            midi_learn: MidiLearnController::new(),
            midi_cc_monitor: None,
            midi_learn_armed: false,
            midi_learn_target: None,
            #[cfg(target_os = "linux")]
            tunnel: tunnel::TunnelSettings::load(),
            windows: None,
            controller,
            product,
        };
        host.load_stored_previews();
        host.observed = host.observe();
        host
    }

    /// One poll of everything that changes without an operator action: editor requests, worker
    /// health and restarts, parameter feedback, device loss and reconnect, MIDI Learn, scenes
    /// the engine recalled, editor pictures, and autosave.
    pub(crate) fn tick(&mut self, now: Instant) {
        self.poll_editor_results();
        if let Ok(product) = self.product.as_mut() {
            // While audio is stopped, the endpoint lends the stopped dispatcher's racks so
            // their recoveries still complete.
            let stopped_dispatcher_racks = self.audio.service_stopped_recoveries();
            product.poll_with_stopped_dispatcher(stopped_dispatcher_racks.as_ref());
        }
        self.reload_requested_racks();
        self.poll_parameter_mirror();
        self.poll_product_diagnostic();
        self.publish_latency_changes();
        if let (Ok(product), Some(control)) = (self.product.as_mut(), self.product_control.as_mut())
        {
            product.finish_live_topology(control);
        }
        self.poll_audio_event();
        self.poll_reconnect(now);
        self.poll_midi_learn();
        self.poll_realtime_scene();
        self.sample_callback_load(now);
        self.poll_previews();
        self.autosave_if_due(now);
        let observed = self.observe();
        if observed != self.observed {
            self.observed = observed;
            self.revision += 1;
        }
    }

    /// Stops audio and the plug-in runtime (its workers and the private editor display). A
    /// clean session is marked as a clean exit; unsaved changes are autosaved and left to the
    /// recovery offer.
    pub(crate) fn shutdown(&mut self) {
        if self.audio.active_format().is_some() {
            let _ = self.audio.stop();
        }
        self.clear_live_handles();
        if self.controller.is_dirty() {
            let _ = self.controller.autosave();
        } else {
            let _ = self.controller.mark_clean_exit();
        }
        self.product = Err("Superposition is shutting down".to_owned());
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
    }

    fn show_fault(&mut self, message: impl Into<String>) {
        self.fault = Some(message.into());
    }

    fn product_mut(&mut self) -> Result<&mut ProductRuntime, String> {
        self.product.as_mut().map_err(|error| error.clone())
    }

    fn rack_index(&self, rack_id: &str) -> Result<usize, String> {
        self.controller
            .document()
            .model
            .racks
            .iter()
            .position(|rack| rack.id.0 == rack_id)
            .ok_or_else(|| format!("rack `{rack_id}` does not exist"))
    }

    fn slot_index(&self, rack_id: &str, slot_id: &str) -> Result<(usize, usize), String> {
        let rack = self.rack_index(rack_id)?;
        self.controller.document().model.racks[rack]
            .slots
            .iter()
            .position(|slot| slot.id.0 == slot_id)
            .map(|slot| (rack, slot))
            .ok_or_else(|| format!("slot `{slot_id}` is not in rack `{rack_id}`"))
    }

    /// Copies current worker parameter values into the session.
    fn sync_worker_parameters(&mut self) -> Result<(), String> {
        let Ok(product) = self.product.as_mut() else {
            return Ok(());
        };
        let mut model = self.controller.document().model.clone();
        product.sync_worker_parameters(&mut model)?;
        if model != self.controller.document().model {
            self.controller.document_mut().model = model;
        }
        Ok(())
    }

    fn saved_states(&self, rack: &Rack) -> Result<Vec<Option<CapturedPluginState>>, String> {
        rack.slots
            .iter()
            .map(|slot| {
                self.controller.load_plugin_state(&slot.id.0).map(|state| {
                    state.map(|(component, controller, metadata)| CapturedPluginState {
                        instance_id: slot.id.0.clone(),
                        component,
                        controller,
                        metadata,
                    })
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("Saved plug-in state is unreadable: {error}"))
    }

    fn autosave_if_due(&mut self, now: Instant) {
        if now < self.next_autosave_at {
            return;
        }
        self.next_autosave_at = now + AUTOSAVE_INTERVAL;
        if self.controller.is_dirty()
            && let Err(error) = self.controller.autosave()
        {
            self.show_fault(format!("Autosave failed: {error}"));
        }
    }

    /// Saves the session, every plug-in's opaque state, and the newest editor pictures while
    /// audio keeps running.
    ///
    /// Every edit is already live in the document, so a failed save never rolls the document
    /// back: it stays dirty and the next save or autosave writes it. The package publish itself
    /// is atomic; see `AtomicFileSessionStore`.
    fn save_session(&mut self) -> Result<(), String> {
        self.sync_worker_parameters()?;
        let model = self.controller.document().model.clone();
        let captures = match self.product.as_mut() {
            Ok(product) => product.capture_plugin_states(&model)?,
            Err(_) => Vec::new(),
        };
        let previews: Vec<EditorPreviewFile> = model
            .racks
            .iter()
            .flat_map(|rack| &rack.slots)
            .filter_map(|slot| self.previews.get(&slot.id.0).cloned())
            .collect();
        self.controller
            .save_with_plugin_states_and_previews(&captures, &previews)
            .map_err(|error| format!("Save failed: {error}"))?;
        self.next_autosave_at = Instant::now() + AUTOSAVE_INTERVAL;
        self.saved_unix_ms = Some(unix_ms(SystemTime::now()));
        self.set_status("Session saved");
        Ok(())
    }

    /// Keeps the recovered document and clears the offer.
    fn restore_recovery(&mut self) {
        self.controller.acknowledge_recovery_offer();
        self.set_status("Recovered session loaded");
    }

    /// Returns to the last explicit save. Loaded racks would keep playing the recovered layout,
    /// so this needs stopped audio.
    fn discard_recovery(&mut self) -> Result<(), String> {
        if self.online {
            return Err("Stop the engine before discarding the recovered session".to_owned());
        }
        self.controller
            .discard_recovery()
            .map_err(|error| format!("Could not discard recovery: {error}"))?;
        self.previews.clear();
        self.load_stored_previews();
        self.current_scene = None;
        self.set_status("Recovery discarded. The last explicit save is loaded.");
        Ok(())
    }

    fn scan_plugins(&mut self) -> Result<usize, String> {
        let count = self
            .product_mut()?
            .scan_standard_locations(true)
            .map_err(|error| format!("Plug-in scan unavailable: {error}"))?;
        self.catalog = self
            .product
            .as_ref()
            .map_or_else(|_| Vec::new(), ProductRuntime::catalog_plugins);
        self.last_scan_unix_ms = Some(unix_ms(SystemTime::now()));
        self.set_status(format!("Scan complete, {count} bundles cataloged"));
        Ok(count)
    }

    fn retry_quarantined_plugin(&mut self, fingerprint: &str) -> Result<(), String> {
        let product = self.product_mut()?;
        let fingerprint = product
            .quarantined_plugins()
            .into_iter()
            .map(|entry| entry.fingerprint)
            .find(|candidate| fingerprint_label(candidate) == fingerprint)
            .ok_or_else(|| format!("`{fingerprint}` is not quarantined"))?;
        product
            .retry_quarantined_plugin(&fingerprint)
            .map_err(|error| format!("Could not allow plug-in retry: {error}"))?;
        self.set_status("Quarantine cleared. Load its rack or start the engine.");
        Ok(())
    }

    fn poll_editor_results(&mut self) {
        let online = self.online;
        while let Some(result) = self
            .product
            .as_mut()
            .ok()
            .and_then(|product| product.poll_native_editor_result(online))
        {
            match result {
                Ok(()) => self.set_status("Plug-in editor open"),
                Err(error) => self.show_fault(error),
            }
        }
    }

    /// Surfaces the newest runtime diagnostic as a fault when it reports one.
    fn poll_product_diagnostic(&mut self) {
        let latest = self
            .product
            .as_ref()
            .ok()
            .and_then(|product| product.diagnostics().last())
            .cloned();
        if latest == self.last_product_diagnostic {
            return;
        }
        self.last_product_diagnostic.clone_from(&latest);
        if let Some(message) = latest
            && [
                "fault",
                "fallback",
                "failed",
                "remains dry",
                "mirror is incomplete",
            ]
            .iter()
            .any(|marker| message.contains(marker))
        {
            self.show_fault(message);
        }
    }

    /// Reads the session's stored editor pictures.
    fn load_stored_previews(&mut self) {
        let ids: Vec<String> = self
            .controller
            .document()
            .model
            .racks
            .iter()
            .flat_map(|rack| rack.slots.iter().map(|slot| slot.id.0.clone()))
            .collect();
        for id in ids {
            match self.controller.load_editor_preview(&id) {
                Ok(Some(file)) => self.insert_preview(file),
                Ok(None) => {}
                Err(error) => self.show_fault(format!("Editor picture unreadable: {error}")),
            }
        }
    }

    fn poll_previews(&mut self) {
        let updates = self
            .product
            .as_mut()
            .map_or_else(|_| Vec::new(), ProductRuntime::take_editor_previews);
        for preview in updates {
            self.insert_preview(preview);
        }
    }

    fn insert_preview(&mut self, file: EditorPreviewFile) {
        if self
            .previews
            .get(&file.instance_id)
            .is_none_or(|existing| existing.captured_at_unix_ms < file.captured_at_unix_ms)
        {
            self.previews.insert(file.instance_id.clone(), file);
        }
    }

    /// Applies parameter changes made in native editors to the session. While MIDI Learn is
    /// armed, the last touched parameter becomes its target.
    fn poll_parameter_mirror(&mut self) {
        let updates = self
            .product
            .as_mut()
            .map_or_else(|_| Vec::new(), ProductRuntime::take_parameter_updates);
        if updates.is_empty() {
            self.flush_parameter_observations();
            return;
        }
        let model = &self.controller.document().model;
        let scene_targets: BTreeSet<(usize, usize, u32)> = if self.product_control.is_some() {
            model
                .scenes
                .iter()
                .flat_map(|scene| &scene.parameter_values)
                .filter_map(|target| {
                    let rack_index = model
                        .racks
                        .iter()
                        .position(|rack| rack.id == target.rack_id)?;
                    let slot_index = model.racks[rack_index]
                        .slots
                        .iter()
                        .position(|slot| slot.id == target.slot_id)?;
                    let parameter_id = target.parameter_id.0.parse().ok()?;
                    Some((rack_index, slot_index, parameter_id))
                })
                .collect()
        } else {
            BTreeSet::new()
        };
        let mut changed = Vec::new();
        for update in updates {
            let Some(slot) = matching_slot(model, &update) else {
                continue;
            };
            let key = (update.rack_index, update.slot_index, update.parameter_id);
            if scene_targets.contains(&key) {
                self.pending_parameter_observations
                    .insert(key, update.value.get());
            }
            if self.midi_learn_armed {
                let target = MidiMappingTarget {
                    rack_index: update.rack_index,
                    slot_index: update.slot_index,
                    parameter_id: update.parameter_id,
                    minimum: 0.0,
                    maximum: 1.0,
                };
                self.midi_learn.arm(target);
                self.midi_learn_target = Some(target);
            }
            if slot
                .parameters
                .values
                .get(&ParameterId(update.parameter_id.to_string()))
                != Some(&update.value)
            {
                changed.push(update);
            }
        }
        if !changed.is_empty() {
            let model = &mut self.controller.document_mut().model;
            for update in changed {
                if let Some(slot) = model
                    .racks
                    .get_mut(update.rack_index)
                    .and_then(|rack| rack.slots.get_mut(update.slot_index))
                {
                    slot.parameters
                        .values
                        .insert(ParameterId(update.parameter_id.to_string()), update.value);
                }
            }
        }
        self.flush_parameter_observations();
    }

    /// Tells the engine's scene cache about values changed in native editors, skipping any the
    /// host has since overwritten.
    fn flush_parameter_observations(&mut self) {
        let model = &self.controller.document().model;
        let Some(control) = self.product_control.as_mut() else {
            return;
        };
        let mut sent = Vec::new();
        for (&(rack, slot, parameter_id), &value) in
            self.pending_parameter_observations.iter().take(64)
        {
            let current = model
                .racks
                .get(rack)
                .and_then(|rack| rack.slots.get(slot))
                .and_then(|slot| {
                    slot.parameters
                        .values
                        .get(&ParameterId(parameter_id.to_string()))
                })
                .map(|current| current.get().to_bits());
            if current != Some(value.to_bits()) {
                sent.push((rack, slot, parameter_id));
                continue;
            }
            if !control.observe_parameter(rack, slot, parameter_id, value) {
                break;
            }
            sent.push((rack, slot, parameter_id));
        }
        for key in sent {
            self.pending_parameter_observations.remove(&key);
        }
    }
}

/// The session slot a mirrored update still describes, or `None` when the slot was replaced.
fn matching_slot<'a>(
    model: &'a sp_model::Session,
    update: &MirroredParameterUpdate,
) -> Option<&'a sp_model::PluginSlot> {
    model
        .racks
        .get(update.rack_index)
        .filter(|rack| rack.id == update.rack_id)
        .and_then(|rack| rack.slots.get(update.slot_index))
        .filter(|slot| {
            slot.id == update.slot_id
                && slot.plugin.fingerprint.digest == update.fingerprint
                && slot.plugin.identity.unique_id == update.class_id
        })
}

/// `algorithm:digest`, the quarantine key clients send back to retry a plug-in.
fn fingerprint_label(fingerprint: &sp_supervisor::BundleFingerprint) -> String {
    format!("{}:{}", fingerprint.algorithm, fingerprint.digest)
}

fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |elapsed| {
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    })
}

enum Request {
    Call {
        method: String,
        params: Value,
        reply: mpsc::Sender<Result<Value, String>>,
    },
    Shutdown,
}

/// Sends calls to the host thread. Cheap to clone; every transport holds one.
#[derive(Clone)]
pub(crate) struct HostHandle {
    requests: mpsc::Sender<Request>,
}

impl HostHandle {
    /// Runs one API call on the host thread and waits for its result.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (reply, result) = mpsc::channel();
        self.requests
            .send(Request::Call {
                method: method.to_owned(),
                params,
                reply,
            })
            .map_err(|_| "the Superposition host has stopped".to_owned())?;
        result
            .recv()
            .map_err(|_| "the Superposition host has stopped".to_owned())?
    }
}

/// The running host thread. [`HostThread::shutdown`] stops audio, workers, and the editor
/// display before the process exits.
pub(crate) struct HostThread {
    handle: HostHandle,
    thread: JoinHandle<()>,
    windows: Option<WindowStream>,
}

impl HostThread {
    pub(crate) fn handle(&self) -> HostHandle {
        self.handle.clone()
    }

    /// The streamed windows, for transports that serve their frames.
    pub(crate) fn windows(&self) -> Option<WindowStream> {
        self.windows.clone()
    }

    pub(crate) fn shutdown(self) {
        if let Some(windows) = &self.windows {
            windows.stop();
        }
        let _ = self.handle.requests.send(Request::Shutdown);
        let _ = self.thread.join();
    }
}

/// Starts the host thread. The host is built on that thread because the platform audio
/// endpoint stays on the thread that created it.
pub(crate) fn spawn(
    controller: SessionController,
    product: Result<ProductRuntime, String>,
) -> Result<HostThread, String> {
    #[cfg(target_os = "linux")]
    let windows = product
        .as_ref()
        .ok()
        .and_then(ProductRuntime::window_stream_socket)
        .map(WindowStream::connect)
        .transpose()?;
    #[cfg(not(target_os = "linux"))]
    let windows = None;
    let (requests, receiver) = mpsc::channel();
    let host_windows = windows.clone();
    let thread = std::thread::Builder::new()
        .name("sp-host".to_owned())
        // The renderer the host builds on engine start is large in a debug build and overflows a
        // default 2 MiB thread stack; the tests run the runtime on the same size (`wine_tests`).
        .stack_size(HOST_STACK_BYTES)
        .spawn(move || {
            let mut host = Host::new(controller, product);
            host.windows = host_windows;
            run(host, &receiver);
        })
        .map_err(|error| format!("cannot start the host thread: {error}"))?;
    Ok(HostThread {
        handle: HostHandle { requests },
        thread,
        windows,
    })
}

fn run(mut host: Host, requests: &mpsc::Receiver<Request>) {
    let mut next_tick = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_tick {
            host.tick(now);
            next_tick = now + TICK_INTERVAL;
        }
        match requests.recv_timeout(next_tick.saturating_duration_since(Instant::now())) {
            Ok(Request::Call {
                method,
                params,
                reply,
            }) => {
                let _ = reply.send(host.call(&method, params));
            }
            Ok(Request::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    host.shutdown();
}
