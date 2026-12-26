//! Real VST3 SDK hosting boundary backed by `vst3-host`.
//!
//! Low-level VST3 COM types stay inside this module. Helper binaries enable
//! `--features sdk`; the main application and engine must never depend on this crate's `sdk`
//! feature.

#![allow(
    clippy::missing_errors_doc,
    reason = "every call returns the host's or plug-in's own refusal"
)]

use std::{cell::OnceCell, collections::BTreeSet};

use vst3_host::Vst3Host;
use vst3_host::audio::{
    AudioBuffers, BusArrangements, BusDirection, MediaType, SpeakerArrangement,
};
use vst3_host::discovery::get_detailed_plugin_info;
use vst3_host::midi::{MidiChannel, MidiEvent};
#[cfg(all(
    any(target_os = "macos", target_os = "linux", windows),
    feature = "editor-window"
))]
use vst3_host::plugin::WindowHandle;

use sp_model::{
    PluginBusConfiguration, PluginBusMetadata, PluginClassScanMetadata, PluginIdentity,
    PluginParameterMetadata,
};

use super::Vst3BundlePath;
use super::adapter::{
    BusRole, MainBusLayout, MidiMessage, ParameterFlags, PluginProcessBlock, ProcessingFormat,
    Vst3BusDescriptor, Vst3BusTopology, Vst3ClassDescriptor, Vst3ClassSelection, Vst3ParameterInfo,
    Vst3StateStreams,
};

#[cfg(all(target_os = "macos", feature = "editor-window"))]
pub use super::editor_window::EditorParentView;
#[cfg(all(windows, feature = "editor-window"))]
pub use super::win32_editor_window::EditorParentView;
#[cfg(all(target_os = "linux", feature = "editor-window"))]
pub use super::x11_editor_window::EditorParentView;

/// Main-thread visualization service that does not own the audio processor.
pub use vst3_host::plugin::MainThreadService;

/// Loading-thread editor access independent of the audio processor.
/// A stale handle rejects calls after its plug-in is unloaded.
pub struct SdkEditorHandle {
    inner: vst3_host::plugin::MainThreadEditorHandle,
    name: String,
    /// Controller parameter IDs, read on first use.
    parameter_ids: OnceCell<BTreeSet<u32>>,
}

impl SdkEditorHandle {
    /// The plug-in's display name.
    #[must_use]
    pub fn plugin_name(&self) -> &str {
        &self.name
    }

    /// Attaches an editor while the processor continues running.
    pub fn open_editor(&self, parent_view: &EditorParentView) -> Result<Vst3EditorSize, SdkError> {
        #[cfg(all(
            any(target_os = "macos", target_os = "linux", windows),
            feature = "editor-window"
        ))]
        {
            let parent = native_parent(parent_view);
            self.inner.open_editor(parent)?;
            let size = self.get_editor_size();
            if size.is_err() {
                let _ = self.inner.close_editor();
            }
            size
        }
        #[cfg(not(all(
            any(target_os = "macos", target_os = "linux", windows),
            feature = "editor-window"
        )))]
        {
            let _ = parent_view;
            Err(SdkError::Host(
                "native editors require editor-window support".to_owned(),
            ))
        }
    }

    /// Fires the open editor's due Linux `IRunLoop` timers and dispatches its ready file
    /// descriptors. JUCE, VSTGUI, and DPF editors paint and take input only from these
    /// callbacks, so the loading thread calls this every pass while the editor is open.
    #[cfg(target_os = "linux")]
    pub fn service_run_loop(&self) {
        self.inner.service_run_loop();
    }

    /// Detaches the editor before its native parent is closed.
    pub fn close_editor(&self) -> Result<(), SdkError> {
        self.inner.close_editor().map_err(SdkError::from)
    }

    /// Returns the editor's validated current size.
    pub fn get_editor_size(&self) -> Result<Vst3EditorSize, SdkError> {
        let (width, height) = self.inner.get_editor_size()?;
        Vst3EditorSize::from_sdk(width, height)
    }

    /// Asks the editor to accept new dimensions.
    pub fn resize_editor(&self, size: Vst3EditorSize) -> Result<Vst3EditorSize, SdkError> {
        let width = i32::try_from(size.width)
            .map_err(|_| SdkError::Host("VST3 editor width exceeds SDK limits".to_owned()))?;
        let height = i32::try_from(size.height)
            .map_err(|_| SdkError::Host("VST3 editor height exceeds SDK limits".to_owned()))?;
        let (width, height) = self.inner.resize_editor(width, height)?;
        Vst3EditorSize::from_sdk(width, height)
    }

    /// Captures the complete opaque state while the processor keeps running.
    pub fn capture_state(&self) -> Result<Vst3StateStreams, SdkError> {
        // Same single-envelope layout as the stopped capture path.
        Ok(Vst3StateStreams {
            component: self.inner.save_state()?,
            controller: Vec::new(),
        })
    }

    /// Reads one normalized controller value while the processor keeps running.
    ///
    /// # Errors
    /// Returns an error if the plug-in has unloaded, has no controller, or has no parameter
    /// with this ID.
    pub fn read_parameter(&self, parameter_id: u32) -> Result<f64, SdkError> {
        let known = if let Some(known) = self.parameter_ids.get() {
            known
        } else {
            let known = self.inner.parameter_ids()?.into_iter().collect();
            self.parameter_ids.get_or_init(|| known)
        };
        if !known.contains(&parameter_id) {
            return Err(SdkError::Host(format!(
                "unknown VST3 parameter {parameter_id}"
            )));
        }
        Ok(self.inner.get_parameter(parameter_id)?)
    }

    /// One controller parameter's metadata and current value, while the processor keeps
    /// running: the audio thread never waits for it.
    ///
    /// # Errors
    /// Returns an error if the plug-in has unloaded, has no controller, or has no parameter
    /// with this ID.
    pub fn parameter_metadata(&self, parameter_id: u32) -> Result<SdkParameterInfo, SdkError> {
        let parameter = self.inner.parameter(parameter_id)?;
        Ok(SdkParameterInfo {
            id: parameter.id,
            name: parameter.name,
            normalized: parameter.value,
            default_normalized: parameter.default,
            unit: parameter.unit,
            step_count: parameter.step_count,
            flags: parameter.flags,
            can_automate: parameter.can_automate,
            is_read_only: parameter.is_read_only,
            is_bypass: parameter.is_bypass,
        })
    }

    /// The controller's text for a normalized value, while the processor keeps running.
    pub fn format_parameter(&self, parameter_id: u32, normalized: f64) -> Result<String, SdkError> {
        Ok(self.inner.format_parameter(parameter_id, normalized)?)
    }
}

/// Placeholder editor parent on platforms or builds without native editor hosting.
#[cfg(not(all(
    any(target_os = "macos", target_os = "linux", windows),
    feature = "editor-window"
)))]
pub struct EditorParentView {
    _private: (),
}

/// The VST3 parent handle for a worker-owned editor window.
#[cfg(all(target_os = "macos", feature = "editor-window"))]
fn native_parent(parent_view: &EditorParentView) -> WindowHandle {
    // SAFETY: the parent token retains its NSView and cannot leave the main thread, so the
    // pointer stays valid while the editor is attached.
    unsafe { WindowHandle::from_nsview(parent_view.as_ptr()) }
}

/// The VST3 parent handle for a worker-owned editor window.
#[cfg(all(target_os = "linux", feature = "editor-window"))]
fn native_parent(parent_view: &EditorParentView) -> WindowHandle {
    WindowHandle::from_x11(parent_view.window_id())
}

/// The VST3 parent handle (`kPlatformTypeHWND`) for a worker-owned editor window.
#[cfg(all(windows, feature = "editor-window"))]
fn native_parent(parent_view: &EditorParentView) -> WindowHandle {
    // SAFETY: the parent token stays on the loading thread with its live window, which the
    // worker destroys only after the plug-in view detaches.
    unsafe { WindowHandle::from_hwnd(parent_view.hwnd()) }
}

/// Matches [`sp_protocol::MAX_FRAMES`] without pulling that crate into the adapter.
pub const SDK_MAX_FRAMES: usize = 256;

/// Errors produced while loading or processing through the VST3 SDK.
#[derive(Debug)]
pub enum SdkError {
    /// Bundle path was rejected before native load.
    InvalidBundle(String),
    /// Native hosting failed.
    Host(String),
}

impl std::fmt::Display for SdkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidBundle(path) => write!(formatter, "invalid VST3 bundle: {path}"),
            Self::Host(detail) => write!(formatter, "VST3 host error: {detail}"),
        }
    }
}

impl std::error::Error for SdkError {}

impl From<vst3_host::Error> for SdkError {
    fn from(error: vst3_host::Error) -> Self {
        Self::Host(error.to_string())
    }
}

/// Normalized parameter metadata exposed without leaking SDK types.
#[derive(Clone, Debug, PartialEq)]
pub struct SdkParameterInfo {
    /// Host-facing parameter identifier.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Current normalized value in `0.0..=1.0`.
    pub normalized: f64,
    /// Default normalized value supplied by the controller.
    pub default_normalized: f64,
    /// Controller-provided unit string.
    pub unit: String,
    /// Number of discrete intervals; zero is continuous.
    pub step_count: i32,
    /// Complete raw VST3 parameter flags.
    pub flags: u32,
    /// Whether the host may automate the parameter.
    pub can_automate: bool,
    /// Whether the parameter is read-only.
    pub is_read_only: bool,
    /// Whether the parameter is a bypass control.
    pub is_bypass: bool,
}

/// Fixed pixel size for a worker-owned native VST3 editor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vst3EditorSize {
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
}

impl Vst3EditorSize {
    /// Converts a controller-supplied signed size into a validated public size.
    pub fn from_sdk(width: i32, height: i32) -> Result<Self, SdkError> {
        let width = u32::try_from(width)
            .ok()
            .filter(|width| *width > 0)
            .ok_or_else(|| SdkError::Host(format!("invalid VST3 editor width {width}")))?;
        let height = u32::try_from(height)
            .ok()
            .filter(|height| *height > 0)
            .ok_or_else(|| SdkError::Host(format!("invalid VST3 editor height {height}")))?;
        Ok(Self { width, height })
    }
}

/// SDK-free editor capability and current worker-owned editor state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vst3EditorMetadata {
    /// Whether the controller advertises a native editor.
    pub supported: bool,
    /// Current native editor size when one is available.
    pub preferred_size: Option<Vst3EditorSize>,
}

/// Opaque, processable VST3 instance owned by a helper process.
struct SdkPlugin {
    plugin: vst3_host::Plugin,
    buffers: AudioBuffers,
    sample_rate_hz: f64,
    block_size: usize,
    pending_control_parameter: Option<u32>,
}

impl SdkPlugin {
    fn load_inactive_class_with_format(
        bundle: &Vst3BundlePath,
        class_id: &str,
        sample_rate_hz: f64,
        block_size: usize,
    ) -> Result<Self, SdkError> {
        if !(sample_rate_hz.is_finite() && sample_rate_hz > 0.0)
            || block_size == 0
            || block_size > SDK_MAX_FRAMES
        {
            return Err(SdkError::Host(format!(
                "format {sample_rate_hz} Hz / block size {block_size} frames must be finite and in 1..={SDK_MAX_FRAMES}"
            )));
        }
        let path = bundle.as_path();
        if !path.exists() {
            return Err(SdkError::InvalidBundle(path.display().to_string()));
        }
        let plugin = Vst3Host::builder()
            .sample_rate(sample_rate_hz)
            .block_size(block_size)
            .input_channels(2)
            .output_channels(2)
            .build()?
            .load_plugin_class(path, class_id)?;
        let output_channels = plugin.output_channel_count().clamp(1, 2);
        let input_channels = plugin
            .bus_arrangements()
            .ok()
            .and_then(|buses| buses.inputs.first().copied())
            .map_or(0, SpeakerArrangement::channel_count)
            .clamp(0, 2);
        let buffers =
            AudioBuffers::new(input_channels, output_channels, block_size, sample_rate_hz);
        Ok(Self {
            plugin,
            buffers,
            sample_rate_hz,
            block_size,
            pending_control_parameter: None,
        })
    }

    /// Returns the configured block size.
    const fn block_size(&self) -> usize {
        self.block_size
    }

    /// Returns reported processing latency in samples.
    fn latency_samples(&self) -> u32 {
        self.plugin.latency_samples()
    }

    /// Lists current parameters.
    fn parameters(&self) -> Result<Vec<SdkParameterInfo>, SdkError> {
        Ok(self
            .plugin
            .get_parameters()?
            .into_iter()
            .map(|parameter| SdkParameterInfo {
                id: parameter.id,
                name: parameter.name,
                normalized: parameter.value,
                default_normalized: parameter.default,
                unit: parameter.unit,
                step_count: parameter.step_count,
                flags: parameter.flags,
                can_automate: parameter.can_automate,
                is_read_only: parameter.is_read_only,
                is_bypass: parameter.is_bypass,
            })
            .collect())
    }

    /// Sets one normalized parameter.
    fn set_parameter(&mut self, id: u32, normalized: f64) -> Result<(), SdkError> {
        self.plugin.set_parameter(id, normalized)?;
        self.pending_control_parameter = Some(id);
        Ok(())
    }

    /// Captures opaque component/controller state.
    fn save_state(&self) -> Result<Vec<u8>, SdkError> {
        Ok(self.plugin.save_state()?)
    }

    /// Restores opaque state while processing is active in the helper.
    ///
    /// Callers must keep the rack muted/bypassed during live restore; scenes must never
    /// invoke this path.
    fn load_state(&mut self, data: &[u8]) -> Result<(), SdkError> {
        self.plugin.load_state(data)?;
        // vst3-host discards the previous pending processor queue on state restore.
        self.pending_control_parameter = None;
        Ok(())
    }

    /// Processes planar `f32` audio in place of the shared-memory block.
    ///
    /// The plug-in reads the first `frames` samples of each input plane, up to its input
    /// channel count; a missing or short plane reads as silence. On success, each output plane
    /// up to its output channel count receives `frames` samples, and the other planes are
    /// zeroed. Variable frame counts up to the configured maximum do not allocate.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError`] when the plug-in rejects the block. The outputs are then unchanged.
    fn process_planar(
        &mut self,
        input: &[&[f32]],
        output: &mut [&mut [f32]],
        frames: usize,
    ) -> Result<(), SdkError> {
        if frames == 0 || frames > self.block_size {
            return Err(SdkError::Host(format!(
                "frame count {frames} exceeds configured block size {}",
                self.block_size
            )));
        }
        // `buffers` holds the channel counts the plug-in was loaded with; vst3-host copies
        // straight between these planes and its own process buffers.
        let inputs = input.len().min(self.buffers.inputs.len());
        let outputs = output.len().min(self.buffers.outputs.len());
        let (planes, extra) = output.split_at_mut(outputs);
        self.plugin
            .process_planar(&input[..inputs], planes, frames)?;
        self.pending_control_parameter = None;
        for destination in extra {
            let fill = frames.min(destination.len());
            destination[..fill].fill(0.0);
        }
        Ok(())
    }

    /// Starts VST3 processing after inactive bus preparation.
    fn start_processing(&mut self) -> Result<(), SdkError> {
        self.plugin.start_processing()?;
        if let Some(parameter_id) = self.pending_control_parameter
            && let Err(error) = self.flush_control_parameters(parameter_id)
        {
            let stop_error = self.plugin.stop_processing().err();
            let detail = match stop_error {
                Some(stop_error) => format!(
                    "could not flush saved parameters before live audio: {error}; \
                     could not stop processing after flush failure: {stop_error}"
                ),
                None => format!("could not flush saved parameters before live audio: {error}"),
            };
            return Err(SdkError::Host(detail));
        }
        Ok(())
    }

    fn flush_control_parameters(&mut self, parameter_id: u32) -> Result<(), SdkError> {
        // Saved writes arrive on the worker processing thread. Querying on the control thread
        // first drains vst3-host's deferred controller mirror so the native editor sees them.
        let _ = self.plugin.get_parameter(parameter_id)?;
        self.buffers.clear();
        truncate_channels(&mut self.buffers.inputs, 0);
        truncate_channels(&mut self.buffers.outputs, 0);
        let result = self.plugin.process_audio(&mut self.buffers);
        restore_channels(&mut self.buffers.inputs, self.block_size);
        restore_channels(&mut self.buffers.outputs, self.block_size);
        result?;
        self.pending_control_parameter = None;
        Ok(())
    }

    /// Stops VST3 processing before state restoration or bus changes.
    fn stop_processing(&mut self) -> Result<(), SdkError> {
        self.plugin.stop_processing()?;
        Ok(())
    }

    /// Returns the instantiated VST3 component class identifier.
    fn class_id(&self) -> &str {
        &self.plugin.info().uid
    }

    /// Returns the component's current audio bus arrangements.
    fn bus_arrangements(&self) -> Result<BusArrangements, SdkError> {
        Ok(self.plugin.bus_arrangements()?)
    }

    /// Returns the current component bus topology without exposing VST3 SDK types.
    fn bus_topology(&self) -> Result<Vst3BusTopology, SdkError> {
        let layout = self.plugin.audio_bus_layout()?;
        let audio_inputs = audio_bus_descriptors(&layout.inputs);
        let audio_outputs = audio_bus_descriptors(&layout.outputs);
        let event_layout = self.plugin.event_bus_layout()?;
        let event_inputs = event_layout
            .inputs
            .into_iter()
            .map(|role| {
                Vst3BusDescriptor::event(match role {
                    vst3_host::audio::EventBusRole::Main => BusRole::Main,
                    vst3_host::audio::EventBusRole::Auxiliary => BusRole::Auxiliary,
                })
            })
            .collect();
        let event_outputs = event_layout
            .outputs
            .into_iter()
            .map(|role| {
                Vst3BusDescriptor::event(match role {
                    vst3_host::audio::EventBusRole::Main => BusRole::Main,
                    vst3_host::audio::EventBusRole::Auxiliary => BusRole::Auxiliary,
                })
            })
            .collect();
        Ok(Vst3BusTopology {
            audio_inputs,
            audio_outputs,
            event_inputs,
            event_outputs,
        })
    }

    /// Negotiates main audio bus arrangements while inactive and rebuilds planar storage.
    fn set_bus_arrangements(
        &mut self,
        inputs: &[SpeakerArrangement],
        outputs: &[SpeakerArrangement],
    ) -> Result<(), SdkError> {
        self.plugin.set_bus_arrangements(inputs, outputs)?;
        let arrangements = self.plugin.bus_arrangements()?;
        let input_channels = arrangements
            .inputs
            .first()
            .map_or(0, |arrangement| arrangement.channel_count())
            .clamp(0, 2);
        let output_channels = arrangements
            .outputs
            .first()
            .map_or(0, |arrangement| arrangement.channel_count())
            .clamp(1, 2);
        self.buffers = AudioBuffers::new(
            input_channels,
            output_channels,
            self.block_size,
            self.sample_rate_hz,
        );
        Ok(())
    }

    /// Activates the first auxiliary audio input as a stereo sidechain while inactive. Its two
    /// planes follow the main input planes passed to [`Self::process_planar`].
    fn activate_sidechain_input(&mut self) -> Result<(), SdkError> {
        self.plugin
            .set_bus_active(MediaType::Audio, BusDirection::Input, 1, true)?;
        // vst3-host feeds flat input planes to the active buses in bus order.
        self.buffers = AudioBuffers::new(
            self.buffers.inputs.len() + 2,
            self.buffers.outputs.len(),
            self.block_size,
            self.sample_rate_hz,
        );
        Ok(())
    }

    /// Activates or deactivates a discovered VST3 bus while inactive.
    fn set_bus_active(
        &mut self,
        media: MediaType,
        direction: BusDirection,
        index: i32,
        active: bool,
    ) -> Result<(), SdkError> {
        self.plugin
            .set_bus_active(media, direction, index, active)?;
        Ok(())
    }

    /// Queues a sample-accurate normalized parameter change for the next process call.
    fn set_parameter_at(
        &mut self,
        id: u32,
        normalized: f64,
        sample_offset: u16,
    ) -> Result<(), SdkError> {
        self.plugin
            .set_parameter_at(id, normalized, i32::from(sample_offset))?;
        Ok(())
    }

    /// Queues a sample-accurate SDK-free MIDI 1.0 message for the next process call.
    fn send_midi_at(&mut self, message: MidiMessage, sample_offset: u16) -> Result<(), SdkError> {
        let event = match message {
            MidiMessage::NoteOn {
                channel,
                note,
                velocity,
            } => MidiEvent::NoteOn {
                channel: midi_channel(channel)?,
                note,
                velocity,
            },
            MidiMessage::NoteOff {
                channel,
                note,
                velocity,
            } => MidiEvent::NoteOff {
                channel: midi_channel(channel)?,
                note,
                velocity,
            },
            MidiMessage::ControlChange {
                channel,
                controller,
                value,
            } => MidiEvent::ControlChange {
                channel: midi_channel(channel)?,
                controller,
                value,
            },
            MidiMessage::PitchBend { channel, value } => MidiEvent::PitchBend {
                channel: midi_channel(channel)?,
                value,
            },
            MidiMessage::ChannelPressure { channel, pressure } => MidiEvent::ChannelAftertouch {
                channel: midi_channel(channel)?,
                pressure,
            },
            MidiMessage::ProgramChange { channel, program } => MidiEvent::ProgramChange {
                channel: midi_channel(channel)?,
                program,
            },
        };
        self.plugin
            .send_midi_event_at(event, i32::from(sample_offset))?;
        Ok(())
    }
}

fn midi_channel(channel: u8) -> Result<MidiChannel, SdkError> {
    MidiChannel::from_index(channel).ok_or_else(|| {
        SdkError::Host(format!(
            "MIDI channel {channel} is outside the valid 0..=15 range"
        ))
    })
}

fn validate_scanner_topology(topology: &Vst3BusTopology) -> Result<(), SdkError> {
    let input_channels = topology
        .audio_inputs
        .first()
        .map_or(0, |bus| bus.channel_count);
    let output_channels = topology
        .audio_outputs
        .first()
        .map_or(0, |bus| bus.channel_count);
    let requested = MainBusLayout::new(
        input_channels,
        output_channels,
        !topology.event_inputs.is_empty(),
    )
    .map_err(|error| SdkError::Host(format!("unsupported VST3 bus layout: {error}")))?;
    topology
        .validate_fixed(requested)
        .map_err(|error| SdkError::Host(format!("unsupported VST3 bus layout: {error}")))
}

fn audio_bus_descriptors(buses: &[vst3_host::audio::AudioBusConfig]) -> Vec<Vst3BusDescriptor> {
    buses
        .iter()
        .enumerate()
        .map(|(index, bus)| {
            Vst3BusDescriptor::audio(
                if index == 0 {
                    BusRole::Main
                } else {
                    BusRole::Auxiliary
                },
                u8::try_from(bus.channel_count).unwrap_or(u8::MAX),
            )
        })
        .collect()
}

fn truncate_channels(channels: &mut [Vec<f32>], frames: usize) {
    for channel in channels {
        if channel.len() > frames {
            channel.truncate(frames);
        }
    }
}

fn restore_channels(channels: &mut [Vec<f32>], block_size: usize) {
    for channel in channels {
        if channel.len() < block_size {
            // Capacity remains `block_size` after truncate, so this does not allocate.
            channel.resize(block_size, 0.0);
        }
    }
}

/// Enumerates and scans the classes of a VST3 bundle inside the scanner helper.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostSdkRackFactory;

impl HostSdkRackFactory {
    /// Enumerates audio-module classes from one VST3 bundle.
    pub fn enumerate_classes(
        &self,
        bundle: &Vst3BundlePath,
    ) -> Result<Vec<Vst3ClassDescriptor>, SdkError> {
        if bundle
            .as_path()
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("vst3")
        {
            return Err(SdkError::InvalidBundle(
                bundle.as_path().display().to_string(),
            ));
        }
        let detailed = get_detailed_plugin_info(bundle.as_path())?;
        let classes = detailed
            .classes
            .into_iter()
            .filter(|class| class.category.contains("Audio Module Class"))
            .map(|class| Vst3ClassDescriptor {
                class_id: class.class_id,
                name: class.name,
                category: class.category,
                version: class.version,
            })
            .collect();
        Ok(classes)
    }

    /// Scans one selected class into the scanner's SDK-free model metadata.
    ///
    /// This method may load the selected class and therefore is restricted to the isolated
    /// scanner helper. It does not start processing or open an editor.
    pub fn scan_class_metadata(
        &self,
        selection: &Vst3ClassSelection,
        format: ProcessingFormat,
    ) -> Result<PluginClassScanMetadata, SdkError> {
        let mut adapter = HostSdkRackAdapter::new();
        adapter.select_module_class(selection, format)?;
        let buses = adapter.discover_buses()?;
        validate_scanner_topology(&buses)?;
        let parameters = adapter.parameters()?;
        let editor = adapter.editor_metadata()?;
        let info = adapter.plugin()?.plugin.info();
        Ok(PluginClassScanMetadata {
            identity: PluginIdentity {
                vendor: info.vendor.clone(),
                name: info.name.clone(),
                unique_id: selection.class_id.clone(),
            },
            version: info.version.clone(),
            buses: plugin_bus_configuration(&buses),
            parameters: parameters.iter().map(plugin_parameter_metadata).collect(),
            editor_supported: editor.supported,
            sidechain_capable: buses.has_stereo_sidechain(),
        })
    }
}

/// One hosted plug-in class of a rack.
///
/// `vst3-host` owns the low-level VST3 component/controller connections. This wrapper imposes
/// Superposition's stricter fixed bus and lifecycle contract around it, converts all SDK objects
/// at the boundary, and retains only preallocated planar buffers in the process path.
pub struct HostSdkRackAdapter {
    plugin: Option<SdkPlugin>,
    lifecycle: HostLifecycle,
    layout: Option<MainBusLayout>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostLifecycle {
    Empty,
    Connected,
    BusesNegotiated,
    BusesActivated,
    Processing,
}

impl HostSdkRackAdapter {
    /// Registers editor access on the loading thread before handing DSP to its worker thread.
    #[must_use]
    pub fn main_thread_editor_handle(&self) -> Option<SdkEditorHandle> {
        let plugin = &self.plugin.as_ref()?.plugin;
        plugin
            .main_thread_editor_handle()
            .map(|inner| SdkEditorHandle {
                inner,
                name: plugin.info().name.clone(),
                parameter_ids: OnceCell::new(),
            })
    }

    /// Registers a main-thread visualization pump for the loaded plug-in.
    ///
    /// The returned handle must remain on this thread and may be pumped while DSP runs.
    /// It becomes inert when the plug-in is unloaded.
    pub fn main_thread_service(&self) -> Option<MainThreadService> {
        self.plugin.as_ref()?.plugin.main_thread_service()
    }

    /// Creates an adapter with no loaded module.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            plugin: None,
            lifecycle: HostLifecycle::Empty,
            layout: None,
        }
    }

    /// Drains the host callback's atomic restart flags without calling into the plug-in.
    pub fn take_plugin_restart_flags(&mut self) -> Result<u32, SdkError> {
        let flags = self.plugin_mut()?.plugin.take_restart_flags();
        Ok(flags.bits().cast_unsigned())
    }

    /// Sets one normalized controller parameter without exposing SDK parameter types.
    ///
    /// The change is queued for the next process block when the adapter is processing.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError`] for a non-finite/out-of-range value, an unknown parameter, or an
    /// unloaded class.
    pub fn set_parameter(&mut self, parameter_id: u32, normalized: f64) -> Result<(), SdkError> {
        if !(normalized.is_finite() && (0.0..=1.0).contains(&normalized)) {
            return Err(SdkError::Host(format!(
                "normalized parameter value {normalized} is outside 0.0..=1.0"
            )));
        }
        self.plugin_mut()?.set_parameter(parameter_id, normalized)
    }

    /// Returns native-editor capability and preferred size without opening an editor.
    pub fn editor_metadata(&self) -> Result<Vst3EditorMetadata, SdkError> {
        let plugin = self.plugin()?;
        if !plugin.plugin.has_editor() {
            return Ok(Vst3EditorMetadata {
                supported: false,
                preferred_size: None,
            });
        }
        let (width, height) = plugin.plugin.get_editor_size()?;
        Ok(Vst3EditorMetadata {
            supported: true,
            preferred_size: Some(Vst3EditorSize::from_sdk(width, height)?),
        })
    }

    /// Captures a complete component-and-controller snapshot while processing is inactive.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError`] when the plug-in is active or an opaque stream cannot be captured.
    pub fn capture_state_streams(&self) -> Result<Vst3StateStreams, SdkError> {
        if self.lifecycle == HostLifecycle::Processing {
            return Err(SdkError::Host(
                "opaque state capture requires stopped VST3 processing".to_owned(),
            ));
        }
        // vst3-host 0.9 stores both streams in one versioned envelope. The outer controller
        // field stays empty because its bytes are already inside the complete envelope.
        Ok(Vst3StateStreams {
            component: self.plugin()?.save_state()?,
            controller: Vec::new(),
        })
    }

    /// Restores a complete snapshot while inactive. The method never starts processing implicitly.
    ///
    /// # Errors
    ///
    /// Returns [`SdkError`] when processing is active or one official restore step fails.
    pub fn restore_state_streams(&mut self, state: &Vst3StateStreams) -> Result<(), SdkError> {
        if self.lifecycle == HostLifecycle::Processing {
            return Err(SdkError::Host(
                "opaque state restore requires stopped VST3 processing".to_owned(),
            ));
        }
        // The library accepts both its complete envelope and legacy raw component bytes. It also
        // synchronizes the controller and restores any controller stream inside the envelope.
        self.plugin_mut()?.load_state(&state.component)?;
        if state.controller.is_empty() {
            return Ok(());
        }
        Err(SdkError::Host(
            "separate controller state is not supported by the combined-state backend".to_owned(),
        ))
    }

    fn plugin(&self) -> Result<&SdkPlugin, SdkError> {
        self.plugin
            .as_ref()
            .ok_or_else(|| SdkError::Host("VST3 class has not been selected".to_owned()))
    }

    fn plugin_mut(&mut self) -> Result<&mut SdkPlugin, SdkError> {
        self.plugin
            .as_mut()
            .ok_or_else(|| SdkError::Host("VST3 class has not been selected".to_owned()))
    }

    fn require_lifecycle(&self, expected: HostLifecycle) -> Result<(), SdkError> {
        if self.lifecycle == expected {
            return Ok(());
        }
        Err(SdkError::Host(format!(
            "invalid VST3 lifecycle transition from {:?}; expected {:?}",
            self.lifecycle, expected
        )))
    }

    /// Loads one concrete module class with its component and controller connected.
    pub fn select_module_class(
        &mut self,
        selection: &Vst3ClassSelection,
        format: ProcessingFormat,
    ) -> Result<(), SdkError> {
        self.require_lifecycle(HostLifecycle::Empty)?;
        if format.maximum_frames > SDK_MAX_FRAMES {
            return Err(SdkError::Host(format!(
                "rack format exceeds SDK fixed buffer capacity {SDK_MAX_FRAMES}"
            )));
        }
        let plugin = SdkPlugin::load_inactive_class_with_format(
            &selection.bundle,
            &selection.class_id,
            format.sample_rate_hz,
            format.maximum_frames,
        )?;
        if plugin.class_id() != selection.class_id {
            return Err(SdkError::Host(format!(
                "vst3-host instantiated class {}, not selected class {}",
                plugin.class_id(),
                selection.class_id
            )));
        }
        self.plugin = Some(plugin);
        self.lifecycle = HostLifecycle::Connected;
        Ok(())
    }

    /// Discovers the exposed buses without changing the active layout.
    pub fn discover_buses(&self) -> Result<Vst3BusTopology, SdkError> {
        match self.lifecycle {
            HostLifecycle::Connected
            | HostLifecycle::BusesNegotiated
            | HostLifecycle::BusesActivated => self.plugin()?.bus_topology(),
            state => Err(SdkError::Host(format!(
                "cannot discover VST3 buses in lifecycle state {state:?}"
            ))),
        }
    }

    /// Requests the fixed main-bus layout, and a stereo sidechain arrangement when the layout
    /// asks for one, while the component is inactive.
    pub fn negotiate_main_buses(&mut self, layout: MainBusLayout) -> Result<(), SdkError> {
        self.require_lifecycle(HostLifecycle::Connected)?;
        let discovered = self.plugin()?.bus_topology()?;
        validate_scanner_topology(&discovered)?;
        let mut arrangements = self.plugin()?.bus_arrangements()?;
        if let Some(main) = arrangements.inputs.first_mut() {
            *main = speaker_arrangement(layout.input_channels);
        }
        if let Some(sidechain) = arrangements
            .inputs
            .get_mut(1)
            .filter(|_| layout.sidechain_input)
        {
            *sidechain = SpeakerArrangement::STEREO;
        }
        arrangements.outputs[0] = speaker_arrangement(layout.output_channels);
        self.plugin_mut()?
            .set_bus_arrangements(&arrangements.inputs, &arrangements.outputs)?;
        self.layout = Some(layout);
        self.lifecycle = HostLifecycle::BusesNegotiated;
        Ok(())
    }

    /// Activates only the accepted main audio/event buses, plus the sidechain input when the
    /// layout asks for one, while inactive.
    pub fn activate_main_buses(&mut self, layout: MainBusLayout) -> Result<(), SdkError> {
        self.require_lifecycle(HostLifecycle::BusesNegotiated)?;
        let discovered = self.plugin()?.bus_topology()?;
        for index in 1..discovered.audio_inputs.len() {
            self.plugin_mut()?.set_bus_active(
                MediaType::Audio,
                BusDirection::Input,
                i32::try_from(index)
                    .map_err(|_| SdkError::Host("too many input buses".to_owned()))?,
                false,
            )?;
        }
        for index in 1..discovered.audio_outputs.len() {
            self.plugin_mut()?.set_bus_active(
                MediaType::Audio,
                BusDirection::Output,
                i32::try_from(index)
                    .map_err(|_| SdkError::Host("too many output buses".to_owned()))?,
                false,
            )?;
        }
        for index in 1..discovered.event_inputs.len() {
            self.plugin_mut()?.set_bus_active(
                MediaType::Event,
                BusDirection::Input,
                i32::try_from(index)
                    .map_err(|_| SdkError::Host("too many event input buses".to_owned()))?,
                false,
            )?;
        }
        for index in 1..discovered.event_outputs.len() {
            self.plugin_mut()?.set_bus_active(
                MediaType::Event,
                BusDirection::Output,
                i32::try_from(index)
                    .map_err(|_| SdkError::Host("too many event output buses".to_owned()))?,
                false,
            )?;
        }
        if layout.input_channels > 0 {
            self.plugin_mut()?
                .set_bus_active(MediaType::Audio, BusDirection::Input, 0, true)?;
        }
        self.plugin_mut()?
            .set_bus_active(MediaType::Audio, BusDirection::Output, 0, true)?;
        if layout.event_input_active && !discovered.event_inputs.is_empty() {
            self.plugin_mut()?
                .set_bus_active(MediaType::Event, BusDirection::Input, 0, true)?;
        }
        if layout.sidechain_input {
            self.plugin_mut()?.activate_sidechain_input()?;
        }
        self.lifecycle = HostLifecycle::BusesActivated;
        Ok(())
    }

    /// Starts processing after bus activation.
    pub fn start_processing(&mut self) -> Result<(), SdkError> {
        self.require_lifecycle(HostLifecycle::BusesActivated)?;
        self.plugin_mut()?.start_processing()?;
        self.lifecycle = HostLifecycle::Processing;
        Ok(())
    }

    /// Stops processing before bus changes, state restoration, or teardown.
    pub fn stop_processing(&mut self) -> Result<(), SdkError> {
        match self.lifecycle {
            HostLifecycle::Processing => {
                self.plugin_mut()?.stop_processing()?;
                // `setProcessing(false)` leaves the component active with the accepted bus
                // arrangement. Keep the adapter at the real pre-start boundary so a later
                // inactive control operation can be followed by `setProcessing(true)` again.
                self.lifecycle = HostLifecycle::BusesActivated;
                Ok(())
            }
            HostLifecycle::BusesActivated => Ok(()),
            state => Err(SdkError::Host(format!(
                "cannot stop VST3 processing in lifecycle state {state:?}"
            ))),
        }
    }

    /// Processes one preallocated planar block.
    pub fn process(&mut self, block: PluginProcessBlock<'_>) -> Result<(), SdkError> {
        self.require_lifecycle(HostLifecycle::Processing)?;
        let PluginProcessBlock {
            frames,
            input,
            output,
            sidechain,
            midi,
            parameter_changes,
        } = block;
        if frames == 0 || frames > self.plugin()?.block_size() {
            return Err(SdkError::Host(format!(
                "process frame count {frames} exceeds prepared capacity"
            )));
        }
        if sidechain.is_some() != self.layout.is_some_and(|layout| layout.sidechain_input) {
            return Err(SdkError::Host(
                "sidechain planes must match the activated sidechain input".to_owned(),
            ));
        }
        for change in parameter_changes.iter() {
            self.plugin_mut()?.set_parameter_at(
                change.parameter_id,
                change.normalized,
                change.sample_offset,
            )?;
        }
        for event in midi.iter() {
            self.plugin_mut()?
                .send_midi_at(event.message, event.sample_offset)?;
        }
        let (input_planes, input_channels) = input.into_parts();
        let (mut output_planes, output_channels) = output.into_parts();
        // Flat planes feed the active input buses in order: main, then sidechain.
        let mut planes: [&[f32]; 4] = [&[]; 4];
        let mut plane_count = usize::from(input_channels);
        planes[..plane_count].copy_from_slice(&input_planes[..plane_count]);
        if let Some(sidechain) = sidechain {
            planes[plane_count..plane_count + 2].copy_from_slice(&sidechain);
            plane_count += 2;
        }
        self.plugin_mut()?.process_planar(
            &planes[..plane_count],
            &mut output_planes[..usize::from(output_channels)],
            frames,
        )?;
        Ok(())
    }

    fn parameters(&self) -> Result<Vec<Vst3ParameterInfo>, SdkError> {
        let parameters = self.plugin()?.parameters()?;
        Ok(parameters
            .into_iter()
            .map(|parameter| Vst3ParameterInfo {
                id: parameter.id,
                short_title: parameter.name.clone(),
                title: parameter.name,
                unit: parameter.unit,
                normalized: parameter.normalized,
                default_normalized: parameter.default_normalized,
                step_count: parameter.step_count,
                flags: ParameterFlags(parameter.flags),
            })
            .collect())
    }

    /// Returns the current processing latency in samples.
    pub fn latency_samples(&self) -> Result<u32, SdkError> {
        Ok(self.plugin()?.latency_samples())
    }
}

impl Default for HostSdkRackAdapter {
    fn default() -> Self {
        Self::new()
    }
}

fn plugin_bus_configuration(topology: &Vst3BusTopology) -> PluginBusConfiguration {
    let inputs = topology
        .audio_inputs
        .iter()
        .chain(&topology.event_inputs)
        .enumerate()
        .map(|(index, bus)| PluginBusMetadata {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            channels: bus.channel_count,
            main: bus.role == BusRole::Main,
            event: matches!(bus.media, super::adapter::BusMedia::Event),
        })
        .collect();
    let outputs = topology
        .audio_outputs
        .iter()
        .chain(&topology.event_outputs)
        .enumerate()
        .map(|(index, bus)| PluginBusMetadata {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            channels: bus.channel_count,
            main: bus.role == BusRole::Main,
            event: matches!(bus.media, super::adapter::BusMedia::Event),
        })
        .collect();
    PluginBusConfiguration { inputs, outputs }
}

fn plugin_parameter_metadata(parameter: &Vst3ParameterInfo) -> PluginParameterMetadata {
    PluginParameterMetadata {
        id: parameter.id,
        name: parameter.title.clone(),
        short_name: parameter.short_title.clone(),
        unit: parameter.unit.clone(),
        default_normalized: parameter
            .default_normalized
            .is_finite()
            .then_some(parameter.default_normalized),
        step_count: parameter.step_count.max(0).cast_unsigned(),
        automatable: parameter.flags.contains(ParameterFlags::CAN_AUTOMATE),
        read_only: parameter.flags.contains(ParameterFlags::READ_ONLY),
        bypass: parameter.flags.contains(ParameterFlags::BYPASS),
    }
}

fn speaker_arrangement(channels: u8) -> SpeakerArrangement {
    match channels {
        1 => SpeakerArrangement::MONO,
        2 => SpeakerArrangement::STEREO,
        _ => SpeakerArrangement::EMPTY,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HostSdkRackFactory, SDK_MAX_FRAMES, SdkPlugin, audio_bus_descriptors,
        plugin_bus_configuration, plugin_parameter_metadata,
    };
    use crate::Vst3BundlePath;
    use crate::adapter::{BusRole, ParameterFlags, Vst3BusTopology, Vst3ParameterInfo};
    use std::env;
    use std::path::PathBuf;
    use vst3_host::audio::AudioBusConfig;

    #[test]
    fn scanner_preserves_discrete_parameter_steps() {
        let mut parameter = Vst3ParameterInfo {
            id: 42,
            title: "Mode".to_owned(),
            short_title: "Mode".to_owned(),
            unit: String::new(),
            normalized: 0.0,
            default_normalized: 0.0,
            step_count: 7,
            flags: ParameterFlags(0),
        };
        assert_eq!(plugin_parameter_metadata(&parameter).step_count, 7);
        parameter.step_count = -1;
        assert_eq!(plugin_parameter_metadata(&parameter).step_count, 0);
    }

    #[test]
    fn scanner_metadata_marks_optional_audio_bus_as_auxiliary() {
        let declared = [
            AudioBusConfig {
                channel_count: 2,
                active: true,
            },
            AudioBusConfig {
                channel_count: 1,
                active: false,
            },
        ];
        let inputs = audio_bus_descriptors(&declared);
        assert_eq!(inputs[0].role, BusRole::Main);
        assert_eq!(inputs[1].role, BusRole::Auxiliary);
        let metadata = plugin_bus_configuration(&Vst3BusTopology {
            audio_inputs: inputs,
            ..Vst3BusTopology::default()
        });
        assert!(metadata.inputs[0].main);
        assert!(!metadata.inputs[1].main);
    }

    #[test]
    fn rejects_non_vst3_extension() {
        let error = HostSdkRackFactory
            .enumerate_classes(&Vst3BundlePath::new("/tmp/not-a-plugin.dylib"))
            .expect_err("extension must be validated");
        assert!(error.to_string().contains("invalid VST3 bundle"));
    }

    #[test]
    fn rejects_missing_bundle_on_load() {
        let error = SdkPlugin::load_inactive_class_with_format(
            &Vst3BundlePath::new("/tmp/definitely-missing.vst3"),
            "class",
            48_000.0,
            SDK_MAX_FRAMES,
        )
        .err()
        .expect("missing bundle must fail");
        assert!(error.to_string().contains("invalid VST3 bundle"));
    }

    #[test]
    fn rejects_oversized_block_size() {
        let error = SdkPlugin::load_inactive_class_with_format(
            &Vst3BundlePath::new("/tmp/definitely-missing.vst3"),
            "class",
            48_000.0,
            SDK_MAX_FRAMES + 1,
        )
        .err()
        .expect("oversized block must fail before filesystem access matters");
        assert!(error.to_string().contains("block size"));
    }

    #[test]
    fn loads_env_bundle_when_configured() {
        let Ok(path) = env::var("SUPERPOSITION_TEST_VST3") else {
            return;
        };
        let path = PathBuf::from(path);
        if !path.exists() {
            return;
        }
        let bundle = Vst3BundlePath::new(path);
        let classes = HostSdkRackFactory
            .enumerate_classes(&bundle)
            .expect("env bundle should list its classes");
        let mut plugin = SdkPlugin::load_inactive_class_with_format(
            &bundle,
            &classes[0].class_id,
            48_000.0,
            SDK_MAX_FRAMES,
        )
        .expect("env bundle should load inactive");
        assert_eq!(plugin.block_size(), SDK_MAX_FRAMES);
        let writable = plugin
            .parameters()
            .expect("parameters should be readable")
            .into_iter()
            .filter(|parameter| !parameter.is_read_only)
            .map(|parameter| (parameter.id, parameter.normalized))
            .collect::<Vec<_>>();
        if let Some(&(last_id, _)) = writable.last() {
            std::thread::scope(|scope| {
                let worker_plugin = &mut plugin;
                scope
                    .spawn(move || {
                        for (id, normalized) in writable {
                            worker_plugin
                                .set_parameter(id, normalized)
                                .expect("saved parameter replay should succeed");
                        }
                    })
                    .join()
                    .expect("parameter replay thread should finish");
            });
            assert_eq!(plugin.pending_control_parameter, Some(last_id));
        }
        plugin
            .start_processing()
            .expect("saved parameters should flush before live processing");
        assert_eq!(plugin.pending_control_parameter, None);
        assert!(
            plugin
                .buffers
                .inputs
                .iter()
                .chain(&plugin.buffers.outputs)
                .all(|channel| channel.len() == SDK_MAX_FRAMES),
            "zero-frame flush must restore preallocated channel lengths"
        );
        let left = [0.1_f32; 128];
        let right = [0.2_f32; 128];
        let input: [&[f32]; 2] = [&left, &right];
        let mut output_left = [0.0_f32; 128];
        let mut output_right = [0.0_f32; 128];
        let mut output: [&mut [f32]; 2] = [&mut output_left, &mut output_right];
        plugin
            .process_planar(&input, &mut output, 128)
            .expect("process should succeed");
        let _ = plugin.parameters();
        let state = plugin.save_state().expect("state capture should succeed");
        plugin
            .load_state(&state)
            .expect("state restore should succeed");
    }
}
