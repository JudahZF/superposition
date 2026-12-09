//! The host's transport-agnostic API: `noun.verb` methods with JSON params and results.
//!
//! `snapshot` returns the whole view and `meters` the cheap per-block readouts. Every other
//! method changes the session and the live runtime together, then bumps the revision that
//! both report, so clients refetch `snapshot` only when it moves. `web/src/engine/hostApi.ts`
//! mirrors these types.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sp_model::{
    PhysicalChannels, RackChannelRoute, RackId, SceneParameterTransition, SlotSidechain,
};

use super::{
    Host, audio,
    edit::{build_id_of, rack_route},
    fingerprint_label,
    scenes::{SceneScope, scene_racks, scope_parameter},
};

/// What a client shows for a rack or a plug-in slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum SlotState {
    Ready,
    Bypassed,
    /// The worker is restarting after a fault (slots).
    Loading,
    /// The worker is restarting after a fault (racks).
    Recovering,
    /// No worker, or audio is stopped.
    NotLoaded,
    /// The plug-in is not installed, or its worker could not load it.
    Missing,
    /// The worker's recovery failed; the rack plays dry.
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum EngineState {
    Offline,
    Online,
    /// Offline after a device loss, waiting for the saved device to return.
    Reconnecting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Native,
    Windows,
}

/// A slot's sidechain source, as sent and shown.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum SidechainSource {
    /// A stereo pair of the input device, zero-based, same block.
    Input { left: u8, right: u8 },
    /// Another rack's post-fader output, one block late.
    Rack { rack_id: String },
}

impl SidechainSource {
    fn of(sidechain: &SlotSidechain) -> Self {
        match sidechain {
            SlotSidechain::PhysicalInput(PhysicalChannels::Stereo { left, right }) => Self::Input {
                left: *left,
                right: *right,
            },
            SlotSidechain::PhysicalInput(PhysicalChannels::Mono { channel }) => Self::Input {
                left: *channel,
                right: *channel,
            },
            SlotSidechain::RackOutput(rack) => Self::Rack {
                rack_id: rack.0.clone(),
            },
        }
    }
}

impl From<SidechainSource> for SlotSidechain {
    fn from(source: SidechainSource) -> Self {
        match source {
            SidechainSource::Input { left, right } => {
                Self::PhysicalInput(PhysicalChannels::Stereo { left, right })
            }
            SidechainSource::Rack { rack_id } => Self::RackOutput(RackId(rack_id)),
        }
    }
}

/// Everything a client can see change between ticks, compared each tick to decide whether the
/// revision moves.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Observed {
    dirty: bool,
    online: bool,
    reconnecting: bool,
    fault: Option<String>,
    status: String,
    current_scene: Option<usize>,
    fade_ms: u32,
    last_diagnostic: Option<String>,
    diagnostics: usize,
    catalog: usize,
    quarantined: usize,
    midi_learn: Option<(usize, usize, u32)>,
    racks: Vec<ObservedRack>,
    #[cfg(target_os = "linux")]
    tunnel: Option<(Option<u32>, bool)>,
}

#[derive(Debug, PartialEq)]
struct ObservedRack {
    state: SlotState,
    latency: Option<u32>,
    restarts: u32,
    restart_failed: bool,
    slots: Vec<(SlotState, bool, Option<u64>)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    revision: u64,
    session: SessionView,
    status: String,
    fault: Option<String>,
    engine: EngineView,
    audio: AudioView,
    midi: MidiView,
    racks: Vec<RackView>,
    pages: Vec<PageView>,
    scenes: Vec<SceneView>,
    active_scene_id: Option<String>,
    fade_ms: u32,
    hot_plugins: Vec<SlotAddress>,
    plugins: PluginsView,
    diagnostics: Vec<String>,
    /// Linux only; `null` elsewhere.
    tunnel: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionView {
    name: String,
    dirty: bool,
    saved_at_ms: Option<u64>,
    recovery: Option<RecoveryView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryView {
    recovered_at_ms: u64,
    explicit_saved_at_ms: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineView {
    state: EngineState,
    output_device: Option<String>,
    input_device: Option<String>,
    sample_rate_hz: u32,
    buffer_frames: u32,
    /// One buffer at the session rate.
    buffer_latency_ms: f32,
    /// Callback load as a fraction of the block period; `null` while offline.
    cpu_load: Option<f32>,
    deadline_misses: Option<u64>,
    restarts: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceView {
    id: String,
    name: String,
    channels: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioView {
    outputs: Vec<DeviceView>,
    inputs: Vec<DeviceView>,
    selected_output_id: Option<String>,
    selected_input_id: Option<String>,
    /// Buffer sizes both selected devices support.
    buffer_choices: Vec<u32>,
    sample_rate_choices: Vec<u32>,
    /// The saved output's name when it is not connected.
    saved_output_missing: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiView {
    ports: Vec<MidiPortView>,
    selected_port_id: Option<String>,
    learn_armed: bool,
    /// `Rack, Plug-in, Parameter` once a control was touched while armed.
    learn_target: Option<String>,
    mappings: Vec<MidiMappingView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiPortView {
    id: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MidiMappingView {
    id: String,
    channel: u8,
    controller: u8,
    target: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent readouts a client shows side by side"
)]
struct RackView {
    id: String,
    name: String,
    route: RackChannelRoute,
    input_label: String,
    output_label: String,
    /// The route only uses channels the selected devices have.
    route_fits: bool,
    gain_db: f32,
    muted: bool,
    bypassed: bool,
    state: SlotState,
    latency_samples: Option<u32>,
    /// Runs Windows plug-ins under Wine and is heard one buffer late.
    pipelined: bool,
    /// Latency beyond the dry-delay limit, so dry bypass and fallback are silent.
    over_dry_limit: bool,
    restarts: u32,
    restart_failed: bool,
    host_update_requested: bool,
    deadline_misses: Option<u64>,
    protocol_rejections: Option<u64>,
    slots: Vec<SlotView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SlotView {
    id: String,
    build_id: String,
    class_id: String,
    name: String,
    vendor: String,
    /// The installed build's platform, matched by fingerprint; `null` when not installed.
    platform: Option<Platform>,
    bypassed: bool,
    sidechain: Option<SidechainSource>,
    /// `SC Drums` or `SC in 7-8`.
    sidechain_label: Option<String>,
    sidechain_capable: bool,
    state: SlotState,
    editor_open: bool,
    preview_captured_at_ms: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PageView {
    id: String,
    name: String,
    rack_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SceneView {
    id: String,
    name: String,
    transition_ms: u32,
    rack_ids: Vec<String>,
    parameter_count: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SlotAddress {
    rack_id: String,
    slot_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginsView {
    catalog: Vec<CatalogView>,
    unavailable: Vec<UnavailableView>,
    quarantined: Vec<QuarantineView>,
    /// Entries scanned before sidechain detection; a rescan refreshes them.
    stale_entries: usize,
    last_scan_at_ms: Option<u64>,
    windows_available: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogView {
    /// Class ID and bundle fingerprint; `slot.add` takes it.
    build_id: String,
    class_id: String,
    name: String,
    vendor: String,
    version: String,
    platform: Platform,
    sidechain_capable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnavailableView {
    name: String,
    vendor: String,
    reason: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QuarantineView {
    /// `algorithm:digest`; `plugin.retryQuarantined` takes it.
    fingerprint: String,
    name: String,
    failures: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Meters {
    revision: u64,
    online: bool,
    cpu_load: Option<f32>,
    deadline_misses: Option<u64>,
    racks: Vec<RackMeter>,
    /// Moves when streamed windows open, change, or close; refetch `window.list` then.
    windows_version: u64,
}

/// Peaks and clipping since the previous `meters` call, left then right.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RackMeter {
    rack_id: String,
    input: [f32; 2],
    output: [f32; 2],
    input_clipped: bool,
    output_clipped: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RackRef {
    rack_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddRack {
    page_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MoveRack {
    rack_id: String,
    to_index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RackControls {
    rack_id: String,
    gain_db: Option<f32>,
    muted: Option<bool>,
    bypassed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RenameRack {
    rack_id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetRoute {
    rack_id: String,
    input: Option<PhysicalChannels>,
    output: PhysicalChannels,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddSlot {
    rack_id: String,
    build_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SwapSlots {
    rack_id: String,
    from: usize,
    to: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SlotBypass {
    rack_id: String,
    slot_id: String,
    bypassed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SlotSidechainParams {
    rack_id: String,
    slot_id: String,
    source: Option<SidechainSource>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SlotPinned {
    rack_id: String,
    slot_id: String,
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddPage {
    name: Option<String>,
    #[serde(default)]
    rack_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageRef {
    page_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RenamePage {
    page_id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PageRack {
    page_id: String,
    rack_id: String,
    included: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SceneRef {
    scene_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SceneParametersParams {
    scene_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScopeParameter {
    rack_id: String,
    slot_id: String,
    parameter_id: String,
    #[serde(default)]
    transition: SceneParameterTransition,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SceneScopeParams {
    #[serde(default)]
    scene_id: Option<String>,
    name: Option<String>,
    transition_ms: Option<u32>,
    rack_ids: Option<Vec<String>>,
    parameters: Option<Vec<ScopeParameter>>,
}

impl From<SceneScopeParams> for SceneScope {
    fn from(params: SceneScopeParams) -> Self {
        Self {
            name: params.name,
            transition_ms: params.transition_ms,
            racks: params
                .rack_ids
                .map(|racks| racks.into_iter().map(RackId).collect()),
            parameters: params.parameters.map(|parameters| {
                parameters
                    .into_iter()
                    .map(|parameter| {
                        scope_parameter(
                            parameter.rack_id,
                            parameter.slot_id,
                            parameter.parameter_id,
                            parameter.transition,
                        )
                    })
                    .collect()
            }),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fade {
    fade_ms: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AudioDevices {
    output_id: String,
    input_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BufferFrames {
    frames: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SampleRate {
    sample_rate_hz: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MidiPort {
    port_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MappingRef {
    mapping_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Quarantined {
    fingerprint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowsProgram {
    path: String,
}

/// Decodes params; `null` reads as `{}`.
fn params<T: DeserializeOwned>(params: Value) -> Result<T, String> {
    let params = if params.is_null() { json!({}) } else { params };
    serde_json::from_value(params).map_err(|error| format!("invalid params: {error}"))
}

fn reply(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| format!("cannot encode result: {error}"))
}

/// Methods that never move the revision: reads, and input to streamed windows (whose changes
/// show in `windowsVersion` and `/window/frames` instead).
const READS: [&str; 5] = [
    "snapshot",
    "meters",
    "scene.parameters",
    "window.list",
    "window.input",
];

impl Host {
    /// Runs one API method. Every method other than a read bumps the revision, whether it
    /// succeeded or not, so clients refetch whatever it changed.
    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let result = self.dispatch(method, params);
        if !READS.contains(&method) {
            self.observed = self.observe();
            self.revision += 1;
        }
        result
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one flat table of every API method reads best"
    )]
    fn dispatch(&mut self, method: &str, args: Value) -> Result<Value, String> {
        let done = |result: Result<(), String>| result.map(|()| Value::Null);
        match method {
            "snapshot" => reply(self.snapshot()),
            "meters" => reply(self.meters()),
            "session.save" => done(self.save_session()),
            "session.restoreRecovery" => {
                self.restore_recovery();
                Ok(Value::Null)
            }
            "session.discardRecovery" => done(self.discard_recovery()),
            "fault.dismiss" => {
                self.fault = None;
                Ok(Value::Null)
            }
            "engine.start" => done(self.start_engine()),
            "engine.stop" => done(self.stop_engine()),
            "audio.refreshDevices" => done(self.refresh_audio_devices()),
            "audio.setDevices" => {
                let AudioDevices {
                    output_id,
                    input_id,
                } = params(args)?;
                done(self.select_audio_devices(&output_id, input_id.as_deref()))
            }
            "audio.setBufferFrames" => {
                let BufferFrames { frames } = params(args)?;
                done(self.set_buffer_frames(frames))
            }
            "audio.setSampleRate" => {
                let SampleRate { sample_rate_hz } = params(args)?;
                done(self.set_sample_rate(sample_rate_hz))
            }
            "midi.refreshPorts" => done(self.refresh_midi_ports()),
            "midi.setPort" => {
                let MidiPort { port_id } = params(args)?;
                done(self.select_midi_port(port_id.as_deref()))
            }
            "midi.armLearn" => done(self.arm_midi_learn()),
            "midi.cancelLearn" => {
                self.cancel_midi_learn();
                self.set_status("MIDI Learn cancelled");
                Ok(Value::Null)
            }
            "midi.removeMapping" => {
                let MappingRef { mapping_id } = params(args)?;
                done(self.remove_midi_mapping(&mapping_id))
            }
            "rack.add" => {
                let AddRack { page_id } = params(args)?;
                let id = self.add_rack(page_id.as_deref())?;
                Ok(json!({ "rackId": id.0 }))
            }
            "rack.remove" => {
                let RackRef { rack_id } = params(args)?;
                done(self.remove_rack(&rack_id))
            }
            "rack.move" => {
                let MoveRack { rack_id, to_index } = params(args)?;
                done(self.move_rack(&rack_id, to_index))
            }
            "rack.setControls" => {
                let RackControls {
                    rack_id,
                    gain_db,
                    muted,
                    bypassed,
                } = params(args)?;
                let rack = &self.controller.document().model.racks[self.rack_index(&rack_id)?];
                let gain_db = gain_db.unwrap_or(rack.gain_db.get());
                let muted = muted.unwrap_or(rack.muted);
                let bypassed = bypassed.unwrap_or(rack.bypassed);
                done(self.set_rack_controls(&rack_id, gain_db, muted, bypassed))
            }
            "rack.rename" => {
                let RenameRack { rack_id, name } = params(args)?;
                done(self.rename_rack(&rack_id, &name))
            }
            "rack.setRoute" => {
                let SetRoute {
                    rack_id,
                    input,
                    output,
                } = params(args)?;
                done(self.set_rack_route(&rack_id, RackChannelRoute { input, output }))
            }
            "rack.load" => {
                let RackRef { rack_id } = params(args)?;
                done(self.load_rack(&rack_id))
            }
            "rack.retryRestart" => {
                let RackRef { rack_id } = params(args)?;
                done(self.retry_rack_restart(&rack_id))
            }
            "slot.add" => {
                let AddSlot { rack_id, build_id } = params(args)?;
                let id = self.add_plugin(&rack_id, &build_id)?;
                Ok(json!({ "slotId": id.0 }))
            }
            "slot.remove" => {
                let SlotAddress { rack_id, slot_id } = params(args)?;
                done(self.remove_slot(&rack_id, &slot_id))
            }
            "slot.swap" => {
                let SwapSlots { rack_id, from, to } = params(args)?;
                done(self.swap_slots(&rack_id, from, to))
            }
            "slot.setBypass" => {
                let SlotBypass {
                    rack_id,
                    slot_id,
                    bypassed,
                } = params(args)?;
                done(self.set_slot_bypass(&rack_id, &slot_id, bypassed))
            }
            "slot.setSidechain" => {
                let SlotSidechainParams {
                    rack_id,
                    slot_id,
                    source,
                } = params(args)?;
                done(self.set_slot_sidechain(&rack_id, &slot_id, source.map(SlotSidechain::from)))
            }
            "slot.setPinned" => {
                let SlotPinned {
                    rack_id,
                    slot_id,
                    pinned,
                } = params(args)?;
                done(self.set_hot_plugin(&rack_id, &slot_id, pinned))
            }
            "editor.open" => {
                let SlotAddress { rack_id, slot_id } = params(args)?;
                done(self.open_editor(&rack_id, &slot_id))
            }
            "editor.close" => {
                let SlotAddress { rack_id, slot_id } = params(args)?;
                done(self.close_editor(&rack_id, &slot_id))
            }
            "page.add" => {
                let AddPage { name, rack_ids } = params(args)?;
                let id = self.add_page(name.as_deref(), &rack_ids)?;
                Ok(json!({ "pageId": id.0 }))
            }
            "page.remove" => {
                let PageRef { page_id } = params(args)?;
                done(self.remove_page(&page_id))
            }
            "page.rename" => {
                let RenamePage { page_id, name } = params(args)?;
                done(self.rename_page(&page_id, &name))
            }
            "page.setRack" => {
                let PageRack {
                    page_id,
                    rack_id,
                    included,
                } = params(args)?;
                done(self.set_page_rack(&page_id, &rack_id, included))
            }
            "scene.parameters" => {
                let SceneParametersParams { scene_id } = params(args)?;
                reply(self.scene_parameter_choices(scene_id.as_deref())?)
            }
            "scene.capture" => {
                let scope: SceneScopeParams = params(args)?;
                if scope.scene_id.is_some() {
                    return Err("scene.capture creates a scene; use scene.edit".to_owned());
                }
                let id = self.capture_scene(scope.into())?;
                Ok(json!({ "sceneId": id.0 }))
            }
            "scene.edit" => {
                let mut scope: SceneScopeParams = params(args)?;
                let scene_id = scope.scene_id.take().ok_or("scene.edit needs sceneId")?;
                done(self.edit_scene(&scene_id, scope.into()))
            }
            "scene.update" => {
                let SceneRef { scene_id } = params(args)?;
                done(self.update_scene(&scene_id))
            }
            "scene.recall" => {
                let SceneRef { scene_id } = params(args)?;
                done(self.recall_scene(&scene_id))
            }
            "scene.setFade" => {
                let Fade { fade_ms } = params(args)?;
                done(self.set_fade(fade_ms))
            }
            "plugin.scan" => {
                let bundles = self.scan_plugins()?;
                Ok(json!({ "bundles": bundles }))
            }
            "plugin.retryQuarantined" => {
                let Quarantined { fingerprint } = params(args)?;
                done(self.retry_quarantined_plugin(&fingerprint))
            }
            "windows.runProgram" => {
                let WindowsProgram { path } = params(args)?;
                self.product_mut()?
                    .run_windows_program(std::path::Path::new(path.trim()))?;
                self.set_status("Windows program started. Rescan plug-ins when it finishes.");
                Ok(Value::Null)
            }
            "window.list" => reply(self.list_windows()),
            "window.input" => done(self.window_input(params(args)?)),
            "window.close" => done(self.close_window(params(args)?)),
            #[cfg(target_os = "linux")]
            "tunnel.start" => done(self.start_tunnel(params(args)?)),
            #[cfg(target_os = "linux")]
            "tunnel.stop" => done(self.stop_tunnel()),
            _ => Err(format!("unknown host method `{method}`")),
        }
    }

    fn installed(&self, slot: &sp_model::PluginSlot) -> bool {
        self.catalog
            .iter()
            .any(|plugin| plugin.descriptor.identity.unique_id == slot.plugin.identity.unique_id)
    }

    fn worker_running(&self, rack: usize) -> bool {
        self.product
            .as_ref()
            .is_ok_and(|product| product.worker_running(rack))
    }

    /// The state a client shows for one plug-in slot.
    pub(super) fn slot_state(&self, rack: usize, slot: usize) -> SlotState {
        let Some(model_slot) = self
            .controller
            .document()
            .model
            .racks
            .get(rack)
            .and_then(|rack| rack.slots.get(slot))
        else {
            return SlotState::NotLoaded;
        };
        let product = self.product.as_ref().ok();
        let running = self.worker_running(rack);
        if !self.installed(model_slot)
            || (running && !product.is_some_and(|product| product.slot_running(rack, slot)))
        {
            SlotState::Missing
        } else if product.is_some_and(|product| product.worker_recovery_failed(rack)) {
            SlotState::Failed
        } else if product.is_some_and(|product| product.worker_recovering(rack)) {
            SlotState::Loading
        } else if !self.online || !running {
            SlotState::NotLoaded
        } else if model_slot.bypassed {
            SlotState::Bypassed
        } else {
            SlotState::Ready
        }
    }

    /// The state a client shows for a rack.
    fn rack_state(&self, rack: usize) -> SlotState {
        let Some(model_rack) = self.controller.document().model.racks.get(rack) else {
            return SlotState::NotLoaded;
        };
        let product = self.product.as_ref().ok();
        if product.is_some_and(|product| product.worker_recovery_failed(rack)) {
            SlotState::Failed
        } else if product.is_some_and(|product| product.worker_recovering(rack)) {
            SlotState::Recovering
        } else if !self.online || (!model_rack.slots.is_empty() && !self.worker_running(rack)) {
            SlotState::NotLoaded
        } else if model_rack.bypassed {
            SlotState::Bypassed
        } else if (0..model_rack.slots.len())
            .any(|slot| self.slot_state(rack, slot) == SlotState::Missing)
        {
            SlotState::Missing
        } else {
            SlotState::Ready
        }
    }

    fn restart_failed(&self, rack: usize) -> bool {
        self.product.as_ref().is_ok_and(|product| {
            product.planned_maintenance_failed(rack) || product.worker_recovery_failed(rack)
        })
    }

    fn editor_open(&self, rack: usize, slot: usize) -> bool {
        self.product
            .as_ref()
            .is_ok_and(|product| product.editor_open(rack, slot))
    }

    pub(super) fn observe(&self) -> Observed {
        let model = &self.controller.document().model;
        let product = self.product.as_ref().ok();
        Observed {
            dirty: self.controller.is_dirty(),
            online: self.online,
            reconnecting: self.reconnect_at.is_some(),
            fault: self.fault.clone(),
            status: self.status.clone(),
            current_scene: self.current_scene,
            fade_ms: self.fade_ms,
            last_diagnostic: product.and_then(|product| product.diagnostics().last().cloned()),
            diagnostics: product.map_or(0, |product| product.diagnostics().len()),
            catalog: self.catalog.len(),
            quarantined: product.map_or(0, crate::ProductRuntime::quarantined_count),
            midi_learn: self
                .midi_learn_target
                .map(|target| (target.rack_index, target.slot_index, target.parameter_id))
                .or(self.midi_learn_armed.then_some((usize::MAX, 0, 0))),
            racks: model
                .racks
                .iter()
                .enumerate()
                .map(|(index, rack)| ObservedRack {
                    state: self.rack_state(index),
                    latency: product.and_then(|product| product.rack_latency_samples(index)),
                    restarts: product.map_or(0, |product| product.rack_restart_count(index)),
                    restart_failed: self.restart_failed(index),
                    slots: rack
                        .slots
                        .iter()
                        .enumerate()
                        .map(|(slot_index, slot)| {
                            (
                                self.slot_state(index, slot_index),
                                self.editor_open(index, slot_index),
                                self.previews
                                    .get(&slot.id.0)
                                    .map(|preview| preview.captured_at_unix_ms),
                            )
                        })
                        .collect(),
                })
                .collect(),
            #[cfg(target_os = "linux")]
            tunnel: crate::platform_audio::tunnel_device().map(|device| {
                let status = device.status();
                (status.sample_rate_hz(), status.is_locked())
            }),
        }
    }

    fn device_view(&self, input: bool) -> Vec<DeviceView> {
        self.audio_devices
            .iter()
            .filter_map(|device| {
                let channels = if input {
                    device.capabilities.max_input_channels
                } else {
                    device.capabilities.max_output_channels
                };
                (channels > 0).then(|| DeviceView {
                    id: device.info.id.as_str().to_owned(),
                    name: device.info.name.clone(),
                    channels,
                })
            })
            .collect()
    }

    fn device_name(&self, id: Option<&sp_audio_io::AudioDeviceId>) -> Option<String> {
        let id = id?;
        self.audio_devices
            .iter()
            .find(|device| &device.info.id == id)
            .map(|device| device.info.name.clone())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "the full client view assembled in one place"
    )]
    fn snapshot(&self) -> Snapshot {
        let model = &self.controller.document().model;
        let product = self.product.as_ref().ok();
        let route = self.selected_route.as_ref();
        let catalog_build = |slot: &sp_model::PluginSlot| {
            self.catalog.iter().find(|plugin| {
                plugin.descriptor.identity.unique_id == slot.plugin.identity.unique_id
                    && plugin.descriptor.fingerprint.digest == slot.plugin.fingerprint.digest
            })
        };
        let rack_name = |id: &RackId| {
            model
                .racks
                .iter()
                .find(|rack| rack.id == *id)
                .map_or("missing rack", |rack| rack.name.as_str())
        };
        let restarts = (0..model.racks.len())
            .map(|rack| product.map_or(0, |product| product.rack_restart_count(rack)))
            .sum();
        #[allow(
            clippy::cast_precision_loss,
            reason = "buffer sizes and rates are far below f32 integer precision"
        )]
        let buffer_latency_ms = self.buffer_frames as f32 * 1_000.0 / self.sample_rate_hz as f32;
        let racks = model
            .racks
            .iter()
            .enumerate()
            .map(|(index, rack)| {
                let rack_route = rack_route(model, rack);
                let diagnostics = self
                    .telemetry
                    .as_ref()
                    .and_then(|telemetry| telemetry.rack_diagnostics(index));
                let latency = product.and_then(|product| product.rack_latency_samples(index));
                RackView {
                    id: rack.id.0.clone(),
                    name: rack.name.clone(),
                    input_label: rack_route.input.map_or_else(
                        || "No input".to_owned(),
                        |input| channels_label("In", input),
                    ),
                    output_label: channels_label("Out", rack_route.output),
                    route_fits: self.route_fits(rack_route),
                    route: rack_route,
                    gain_db: rack.gain_db.get(),
                    muted: rack.muted,
                    bypassed: rack.bypassed,
                    state: self.rack_state(index),
                    latency_samples: latency,
                    pipelined: product.is_some_and(|product| product.rack_is_pipelined(index)),
                    over_dry_limit: latency.is_some_and(|latency| {
                        usize::try_from(latency).unwrap_or(usize::MAX)
                            > sp_engine::MAX_DRY_DELAY_FRAMES
                    }),
                    restarts: product.map_or(0, |product| product.rack_restart_count(index)),
                    restart_failed: self.restart_failed(index),
                    host_update_requested: product
                        .is_some_and(|product| product.rack_restart_flags(index) != 0),
                    deadline_misses: diagnostics.as_ref().map(|d| d.deadline_misses),
                    protocol_rejections: diagnostics.as_ref().map(|d| d.protocol_rejections),
                    slots: rack
                        .slots
                        .iter()
                        .enumerate()
                        .map(|(slot_index, slot)| {
                            let build = catalog_build(slot);
                            SlotView {
                                id: slot.id.0.clone(),
                                build_id: build_id_of(&slot.plugin),
                                class_id: slot.plugin.identity.unique_id.clone(),
                                name: slot.plugin.identity.name.clone(),
                                vendor: slot.plugin.identity.vendor.clone(),
                                platform: build.map(|build| {
                                    if build.windows {
                                        Platform::Windows
                                    } else {
                                        Platform::Native
                                    }
                                }),
                                bypassed: slot.bypassed,
                                sidechain: slot.sidechain.as_ref().map(SidechainSource::of),
                                sidechain_label: slot.sidechain.as_ref().map(|sidechain| {
                                    match sidechain {
                                        SlotSidechain::PhysicalInput(channels) => {
                                            channels_label("SC in", *channels)
                                        }
                                        SlotSidechain::RackOutput(id) => {
                                            format!("SC {}", rack_name(id))
                                        }
                                    }
                                }),
                                sidechain_capable: self.accepts_sidechain(slot),
                                state: self.slot_state(index, slot_index),
                                editor_open: self.editor_open(index, slot_index),
                                preview_captured_at_ms: self
                                    .previews
                                    .get(&slot.id.0)
                                    .map(|preview| preview.captured_at_unix_ms),
                            }
                        })
                        .collect(),
                }
            })
            .collect();
        Snapshot {
            revision: self.revision,
            session: SessionView {
                name: self.controller.root().file_stem().map_or_else(
                    || "Untitled".to_owned(),
                    |stem| stem.to_string_lossy().into_owned(),
                ),
                dirty: self.controller.is_dirty(),
                saved_at_ms: self.saved_unix_ms,
                recovery: self.controller.recovery_offer().map(|offer| RecoveryView {
                    recovered_at_ms: offer.recovered_at_unix_ms,
                    explicit_saved_at_ms: offer.explicit_saved_at_unix_ms,
                }),
            },
            status: self.status.clone(),
            fault: self.fault.clone(),
            engine: EngineView {
                state: if self.online {
                    EngineState::Online
                } else if self.reconnect_at.is_some() {
                    EngineState::Reconnecting
                } else {
                    EngineState::Offline
                },
                output_device: self.device_name(route.map(|route| &route.output)),
                input_device: self.device_name(route.and_then(|route| route.input.as_ref())),
                sample_rate_hz: self.sample_rate_hz,
                buffer_frames: self.buffer_frames,
                buffer_latency_ms,
                cpu_load: self.callback_load,
                deadline_misses: self.deadline_misses(),
                restarts,
            },
            audio: AudioView {
                outputs: self.device_view(false),
                inputs: self.device_view(true),
                selected_output_id: route.map(|route| route.output.as_str().to_owned()),
                selected_input_id: route
                    .and_then(|route| route.input.as_ref())
                    .map(|id| id.as_str().to_owned()),
                buffer_choices: route.map_or_else(Vec::new, |route| {
                    audio::available_buffer_frames(&self.audio_devices, route)
                }),
                sample_rate_choices: sp_audio_io::PRODUCT_SAMPLE_RATES_HZ.to_vec(),
                saved_output_missing: route
                    .is_none()
                    .then_some(model.audio_settings.as_ref())
                    .flatten()
                    .map(|saved| saved.output.name.clone()),
            },
            midi: MidiView {
                ports: self
                    .midi_ports
                    .iter()
                    .map(|port| MidiPortView {
                        id: port.id.as_str().to_owned(),
                        name: port.name.clone(),
                    })
                    .collect(),
                selected_port_id: self.selected_midi.as_ref().map(|id| id.as_str().to_owned()),
                learn_armed: self.midi_learn_armed,
                learn_target: self.midi_learn_label(),
                mappings: model
                    .midi_mappings
                    .iter()
                    .map(|mapping| {
                        let target = model
                            .racks
                            .iter()
                            .find(|rack| rack.id == mapping.target.rack_id)
                            .and_then(|rack| {
                                let slot = rack
                                    .slots
                                    .iter()
                                    .find(|slot| slot.id == mapping.target.slot_id)?;
                                Some(self.parameter_label(rack, slot, &mapping.target.parameter_id))
                            })
                            .unwrap_or_else(|| mapping.target.parameter_id.0.clone());
                        MidiMappingView {
                            id: mapping.id.0.clone(),
                            channel: mapping.source.channel,
                            controller: mapping.source.controller,
                            target,
                        }
                    })
                    .collect(),
            },
            racks,
            pages: model
                .pages
                .iter()
                .map(|page| PageView {
                    id: page.id.0.clone(),
                    name: page.name.clone(),
                    rack_ids: page.racks.iter().map(|id| id.0.clone()).collect(),
                })
                .collect(),
            scenes: model
                .scenes
                .iter()
                .map(|scene| SceneView {
                    id: scene.id.0.clone(),
                    name: scene.name.clone(),
                    transition_ms: scene.transition_ms,
                    rack_ids: scene_racks(scene).into_iter().map(|id| id.0).collect(),
                    parameter_count: scene.parameter_values.len(),
                })
                .collect(),
            active_scene_id: self
                .current_scene
                .and_then(|index| model.scenes.get(index))
                .map(|scene| scene.id.0.clone()),
            fade_ms: self.fade_ms,
            hot_plugins: model
                .hot_plugins
                .iter()
                .map(|pin| SlotAddress {
                    rack_id: pin.rack_id.0.clone(),
                    slot_id: pin.slot_id.0.clone(),
                })
                .collect(),
            plugins: PluginsView {
                catalog: self
                    .catalog
                    .iter()
                    .map(|plugin| CatalogView {
                        build_id: build_id_of(&plugin.descriptor),
                        class_id: plugin.descriptor.identity.unique_id.clone(),
                        name: plugin.descriptor.identity.name.clone(),
                        vendor: plugin.descriptor.identity.vendor.clone(),
                        version: plugin.descriptor.fingerprint.plugin_version.clone(),
                        platform: if plugin.windows {
                            Platform::Windows
                        } else {
                            Platform::Native
                        },
                        sidechain_capable: plugin.sidechain_capable,
                    })
                    .collect(),
                unavailable: product.map_or_else(Vec::new, |product| {
                    product
                        .unavailable_plugins()
                        .into_iter()
                        .map(|entry| UnavailableView {
                            name: entry.name,
                            vendor: entry.vendor,
                            reason: entry.reason,
                        })
                        .collect()
                }),
                quarantined: product.map_or_else(Vec::new, |product| {
                    product
                        .quarantined_plugins()
                        .into_iter()
                        .map(|entry| QuarantineView {
                            fingerprint: fingerprint_label(&entry.fingerprint),
                            name: entry.name,
                            failures: entry.failures,
                        })
                        .collect()
                }),
                stale_entries: product.map_or(0, crate::ProductRuntime::stale_catalog_entries),
                last_scan_at_ms: self.last_scan_unix_ms,
                windows_available: product.is_some_and(crate::ProductRuntime::windows_available),
            },
            diagnostics: match &self.product {
                Ok(product) => product.diagnostics().to_vec(),
                Err(error) => vec![error.clone()],
            },
            #[cfg(target_os = "linux")]
            tunnel: serde_json::to_value(self.tunnel_status()).ok(),
            #[cfg(not(target_os = "linux"))]
            tunnel: None,
        }
    }

    /// Peaks and clipping since the previous call. One logical reader: two clients polling
    /// together each see part of the peaks.
    fn meters(&self) -> Meters {
        let model = &self.controller.document().model;
        let racks = self.telemetry.as_ref().map_or_else(Vec::new, |telemetry| {
            model
                .racks
                .iter()
                .enumerate()
                .map(|(index, rack)| {
                    let input = telemetry.take_rack_input_meter(index);
                    let output = telemetry.take_rack_output_meter(index);
                    RackMeter {
                        rack_id: rack.id.0.clone(),
                        input: input.map_or([0.0; 2], |meter| meter.peak),
                        output: output.map_or([0.0; 2], |meter| meter.peak),
                        input_clipped: input.is_some_and(|meter| meter.clipped),
                        output_clipped: output.is_some_and(|meter| meter.clipped),
                    }
                })
                .collect()
        });
        Meters {
            revision: self.revision,
            online: self.online,
            cpu_load: self.callback_load,
            deadline_misses: self.deadline_misses(),
            racks,
            windows_version: self
                .windows
                .as_ref()
                .map_or(0, super::WindowStream::version),
        }
    }
}

/// `In 1`, `Out 1-2`, or `SC in 3/5` for a channel selection, one-based.
fn channels_label(prefix: &str, channels: PhysicalChannels) -> String {
    match channels {
        PhysicalChannels::Mono { channel } => format!("{prefix} {}", u16::from(channel) + 1),
        PhysicalChannels::Stereo { left, right } if u16::from(right) == u16::from(left) + 1 => {
            format!("{prefix} {}-{}", u16::from(left) + 1, u16::from(right) + 1)
        }
        PhysicalChannels::Stereo { left, right } => {
            format!("{prefix} {}/{}", u16::from(left) + 1, u16::from(right) + 1)
        }
    }
}
