//! SDK-free types between the worker and its VST3 backend: bus layouts, bounded event queues,
//! and process blocks.
//!
//! This module deliberately contains no `vst3` or `vst3-host` types. That keeps the SDK
//! replaceable and makes layout behavior testable without loading a third-party plug-in.

use std::error::Error;
use std::fmt;

use crate::Vst3BundlePath;

/// Maximum MIDI events accepted by one slot per block.
pub const MAX_RACK_MIDI_EVENTS: usize = 256;
/// Maximum parameter changes accepted by one slot per block.
pub const MAX_RACK_PARAMETER_CHANGES: usize = 256;

/// One class selected from a VST3 module.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vst3ClassSelection {
    /// Bundle that owns the selected class.
    pub bundle: Vst3BundlePath,
    /// Stable VST3 class identifier supplied by module enumeration.
    pub class_id: String,
}

impl Vst3ClassSelection {
    /// Creates an explicit module/class selection.
    #[must_use]
    pub fn new(bundle: Vst3BundlePath, class_id: impl Into<String>) -> Self {
        Self {
            bundle,
            class_id: class_id.into(),
        }
    }
}

/// Class metadata returned by an isolated module enumeration operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vst3ClassDescriptor {
    /// Stable VST3 class identifier.
    pub class_id: String,
    /// User-visible class name.
    pub name: String,
    /// SDK category such as `Audio Module Class`.
    pub category: String,
    /// Vendor supplied version string, if available.
    pub version: String,
}

/// A fixed processing format negotiated before a plug-in is activated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessingFormat {
    /// Fixed sample rate; alpha workers currently use 48 kHz.
    pub sample_rate_hz: f64,
    /// Maximum frames in any process call.
    pub maximum_frames: usize,
}

impl ProcessingFormat {
    /// Creates a valid processing format.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::InvalidProcessingFormat`] for an invalid sample rate or block
    /// capacity.
    pub fn new(sample_rate_hz: f64, maximum_frames: usize) -> Result<Self, LayoutError> {
        if !(sample_rate_hz.is_finite() && sample_rate_hz > 0.0) || maximum_frames == 0 {
            return Err(LayoutError::InvalidProcessingFormat {
                sample_rate_hz,
                maximum_frames,
            });
        }
        Ok(Self {
            sample_rate_hz,
            maximum_frames,
        })
    }
}

/// The fixed bus arrangement supported by an alpha rack: the main buses plus, optionally, a
/// stereo sidechain on the first auxiliary audio input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MainBusLayout {
    /// Main audio input channel count: 0 for an instrument, 1 for mono, or 2 for stereo.
    pub input_channels: u8,
    /// Main audio output channel count: 1 for mono or 2 for stereo.
    pub output_channels: u8,
    /// Whether the single main event input bus is active.
    pub event_input_active: bool,
    /// Whether the first auxiliary audio input is negotiated to stereo and activated as a
    /// sidechain. Every other auxiliary bus stays inactive.
    pub sidechain_input: bool,
}

impl MainBusLayout {
    /// Creates and validates a fixed main-bus layout without a sidechain.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::UnsupportedChannelCount`] for layouts outside the alpha contract.
    pub const fn new(
        input_channels: u8,
        output_channels: u8,
        event_input_active: bool,
    ) -> Result<Self, LayoutError> {
        if input_channels > 2 {
            return Err(LayoutError::UnsupportedChannelCount {
                direction: BusDirection::Input,
                channels: input_channels,
            });
        }
        if output_channels != 1 && output_channels != 2 {
            return Err(LayoutError::UnsupportedChannelCount {
                direction: BusDirection::Output,
                channels: output_channels,
            });
        }
        Ok(Self {
            input_channels,
            output_channels,
            event_input_active,
            sidechain_input: false,
        })
    }
}

/// Direction of a VST3 bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BusDirection {
    /// A plug-in input bus.
    Input,
    /// A plug-in output bus.
    Output,
}

/// Media transported by a VST3 bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BusMedia {
    /// Planar `f32` audio.
    Audio,
    /// VST events, including MIDI 1.0 messages.
    Event,
}

/// VST3 bus role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BusRole {
    /// The one routable main bus.
    Main,
    /// An auxiliary bus. Only the first auxiliary audio input can be activated, as a stereo
    /// sidechain; the rest stay inactive.
    Auxiliary,
}

/// One discovered VST3 bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Vst3BusDescriptor {
    /// Whether the bus is audio or event media.
    pub media: BusMedia,
    /// Whether the bus is main or auxiliary.
    pub role: BusRole,
    /// Audio channels on this bus; event buses always use zero.
    pub channel_count: u8,
}

impl Vst3BusDescriptor {
    /// Creates a discovered audio bus.
    #[must_use]
    pub const fn audio(role: BusRole, channel_count: u8) -> Self {
        Self {
            media: BusMedia::Audio,
            role,
            channel_count,
        }
    }

    /// Creates a discovered event bus.
    #[must_use]
    pub const fn event(role: BusRole) -> Self {
        Self {
            media: BusMedia::Event,
            role,
            channel_count: 0,
        }
    }
}

/// Complete bus discovery result for a selected VST3 component.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Vst3BusTopology {
    /// Audio input buses in component order.
    pub audio_inputs: Vec<Vst3BusDescriptor>,
    /// Audio output buses in component order.
    pub audio_outputs: Vec<Vst3BusDescriptor>,
    /// Event input buses in component order.
    pub event_inputs: Vec<Vst3BusDescriptor>,
    /// Event output buses in component order.
    pub event_outputs: Vec<Vst3BusDescriptor>,
}

impl Vst3BusTopology {
    /// Whether the first auxiliary audio input has two channels, the only sidechain
    /// arrangement the adapter activates.
    #[must_use]
    pub fn has_stereo_sidechain(&self) -> bool {
        self.audio_inputs
            .get(1)
            .is_some_and(|bus| bus.channel_count == 2)
    }

    /// Validates the alpha fixed-bus contract after bus negotiation.
    ///
    /// A component may expose no audio input (instrument). The routable main audio buses must
    /// be first. A requested sidechain needs a stereo first auxiliary input; other auxiliary
    /// buses stay inactive. Exactly one main audio output is required.
    ///
    /// # Errors
    ///
    /// Returns a detailed [`LayoutError`] for unsupported or dynamically-changing topology.
    pub fn validate_fixed(&self, expected: MainBusLayout) -> Result<(), LayoutError> {
        validate_audio_buses(
            &self.audio_inputs,
            BusDirection::Input,
            expected.input_channels,
            true,
        )?;
        validate_audio_buses(
            &self.audio_outputs,
            BusDirection::Output,
            expected.output_channels,
            false,
        )?;
        validate_event_buses(
            &self.event_inputs,
            BusDirection::Input,
            expected.event_input_active,
        )?;
        validate_event_buses(&self.event_outputs, BusDirection::Output, false)?;
        if expected.sidechain_input && !self.has_stereo_sidechain() {
            return Err(LayoutError::UnsupportedSidechain {
                channels: self.audio_inputs.get(1).map_or(0, |bus| bus.channel_count),
            });
        }
        Ok(())
    }
}

fn validate_audio_buses(
    buses: &[Vst3BusDescriptor],
    direction: BusDirection,
    expected_channels: u8,
    input_can_be_absent: bool,
) -> Result<(), LayoutError> {
    if buses.is_empty() && input_can_be_absent && expected_channels == 0 {
        return Ok(());
    }
    if buses.is_empty() {
        return Err(LayoutError::UnexpectedBusCount {
            media: BusMedia::Audio,
            direction,
            expected: 1,
            actual: 0,
        });
    }
    let actual_channels = buses[0].channel_count;
    if actual_channels != expected_channels {
        return Err(LayoutError::NegotiatedChannelMismatch {
            direction,
            expected: expected_channels,
            actual: actual_channels,
        });
    }
    Ok(())
}

fn validate_event_buses(
    buses: &[Vst3BusDescriptor],
    direction: BusDirection,
    should_be_active: bool,
) -> Result<(), LayoutError> {
    let mut roles = buses.iter().map(|bus| bus.role);
    if roles.next().is_some_and(|role| role != BusRole::Main)
        || roles.any(|role| role != BusRole::Auxiliary)
    {
        return Err(LayoutError::SidechainOrAuxiliaryBus { direction });
    }
    if should_be_active && buses.is_empty() {
        return Err(LayoutError::MissingEventInput);
    }
    Ok(())
}

/// An unsupported fixed-bus or processing-format request.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutError {
    /// Input or output channels exceed the supported alpha contract.
    UnsupportedChannelCount {
        /// The main-bus direction with the invalid count.
        direction: BusDirection,
        /// Requested number of channels.
        channels: u8,
    },
    /// The adapter reported an auxiliary or malformed bus where the main bus is required.
    SidechainOrAuxiliaryBus {
        /// Direction of the unsupported bus.
        direction: BusDirection,
    },
    /// The number of discovered buses does not match the fixed contract.
    UnexpectedBusCount {
        /// Media type whose bus count is incompatible.
        media: BusMedia,
        /// Direction whose bus count is incompatible.
        direction: BusDirection,
        /// Expected bus count.
        expected: usize,
        /// Actual bus count.
        actual: usize,
    },
    /// A plugin exposes no main event input despite an active event-input request.
    MissingEventInput,
    /// A requested sidechain has no stereo first auxiliary audio input.
    UnsupportedSidechain {
        /// Channels on the first auxiliary audio input, or zero when there is none.
        channels: u8,
    },
    /// A negotiated main bus did not retain the requested channel count.
    NegotiatedChannelMismatch {
        /// Main-bus direction with an incompatible result.
        direction: BusDirection,
        /// Host requested channel count.
        expected: u8,
        /// Component's negotiated channel count.
        actual: u8,
    },
    /// The worker attempted a malformed processing format.
    InvalidProcessingFormat {
        /// Requested sample rate.
        sample_rate_hz: f64,
        /// Requested maximum frames.
        maximum_frames: usize,
    },
}

impl fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedChannelCount {
                direction,
                channels,
            } => write!(
                formatter,
                "unsupported {direction:?} main-bus channel count {channels}"
            ),
            Self::SidechainOrAuxiliaryBus { direction } => write!(
                formatter,
                "main {direction:?} bus is missing, misplaced, or malformed"
            ),
            Self::UnexpectedBusCount {
                media,
                direction,
                expected,
                actual,
            } => write!(
                formatter,
                "unsupported {media:?} {direction:?} bus count {actual}; expected {expected}"
            ),
            Self::MissingEventInput => {
                formatter.write_str("requested event input is not available")
            }
            Self::UnsupportedSidechain { channels } => write!(
                formatter,
                "sidechain needs a stereo auxiliary input; found {channels} channels"
            ),
            Self::NegotiatedChannelMismatch {
                direction,
                expected,
                actual,
            } => write!(
                formatter,
                "{direction:?} main bus negotiated {actual} channels; expected {expected}"
            ),
            Self::InvalidProcessingFormat {
                sample_rate_hz,
                maximum_frames,
            } => write!(
                formatter,
                "invalid processing format {sample_rate_hz} Hz / {maximum_frames} frames"
            ),
        }
    }
}

impl Error for LayoutError {}

/// A MIDI 1.0 message represented without SDK types.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MidiMessage {
    /// A note-on message.
    NoteOn {
        /// Zero-based MIDI channel.
        channel: u8,
        /// MIDI note number.
        note: u8,
        /// MIDI velocity.
        velocity: u8,
    },
    /// A note-off message.
    NoteOff {
        /// Zero-based MIDI channel.
        channel: u8,
        /// MIDI note number.
        note: u8,
        /// MIDI release velocity.
        velocity: u8,
    },
    /// A MIDI continuous controller message.
    ControlChange {
        /// Zero-based MIDI channel.
        channel: u8,
        /// MIDI CC number.
        controller: u8,
        /// MIDI CC value.
        value: u8,
    },
    /// A 14-bit pitch bend value.
    PitchBend {
        /// Zero-based MIDI channel.
        channel: u8,
        /// Pitch bend in `0..=16383`.
        value: u16,
    },
    /// Channel pressure / aftertouch.
    ChannelPressure {
        /// Zero-based MIDI channel.
        channel: u8,
        /// MIDI pressure value.
        pressure: u8,
    },
    /// A MIDI program-change message.
    ProgramChange {
        /// Zero-based MIDI channel.
        channel: u8,
        /// MIDI program number.
        program: u8,
    },
}

impl MidiMessage {
    /// Returns whether this message must displace a less-important event when the queue is full.
    #[must_use]
    pub const fn is_note_off(self) -> bool {
        matches!(self, Self::NoteOff { .. })
    }

    const fn is_continuous(self) -> bool {
        matches!(
            self,
            Self::ControlChange { .. } | Self::PitchBend { .. } | Self::ChannelPressure { .. }
        )
    }
}

/// One sample-accurate MIDI event for a processing block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimedMidiMessage {
    /// MIDI message payload.
    pub message: MidiMessage,
    /// Sample offset within the current block.
    pub sample_offset: u16,
}

/// A bounded, allocation-free MIDI event queue.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundedMidiEvents<const CAPACITY: usize> {
    entries: [Option<TimedMidiMessage>; CAPACITY],
    len: usize,
}

impl<const CAPACITY: usize> Default for BoundedMidiEvents<CAPACITY> {
    fn default() -> Self {
        Self {
            entries: [None; CAPACITY],
            len: 0,
        }
    }
}

impl<const CAPACITY: usize> BoundedMidiEvents<CAPACITY> {
    /// Clears queued events while retaining the fixed backing storage.
    pub fn clear(&mut self) {
        self.entries[..self.len].fill(None);
        self.len = 0;
    }

    /// Returns queued events in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &TimedMidiMessage> {
        self.entries[..self.len].iter().flatten()
    }

    /// Adds a MIDI event without allocating.
    ///
    /// On saturation a note-off replaces the earliest continuous event, if one exists. This
    /// protects note release from controller floods. Other events are rejected so the caller can
    /// increment a bounded-drop diagnostic.
    ///
    /// # Errors
    ///
    /// Returns [`QueueFull`] when the storage is full and no continuous event can be displaced.
    pub fn push_preserving_note_off(&mut self, event: TimedMidiMessage) -> Result<(), QueueFull> {
        if self.len < CAPACITY {
            self.entries[self.len] = Some(event);
            self.len += 1;
            return Ok(());
        }
        if event.message.is_note_off()
            && let Some(index) = self.entries[..self.len]
                .iter()
                .position(|entry| entry.is_some_and(|entry| entry.message.is_continuous()))
        {
            self.entries[index] = Some(event);
            return Ok(());
        }
        Err(QueueFull)
    }
}

/// A sample-accurate normalized parameter change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedParameterChange {
    /// Stable VST3 parameter identifier.
    pub parameter_id: u32,
    /// Normalized value in `0.0..=1.0`.
    pub normalized: f64,
    /// Sample offset within the current block.
    pub sample_offset: u16,
}

/// A bounded, coalescing parameter-change queue.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundedParameterChanges<const CAPACITY: usize> {
    entries: [Option<TimedParameterChange>; CAPACITY],
    len: usize,
}

impl<const CAPACITY: usize> Default for BoundedParameterChanges<CAPACITY> {
    fn default() -> Self {
        Self {
            entries: [None; CAPACITY],
            len: 0,
        }
    }
}

impl<const CAPACITY: usize> BoundedParameterChanges<CAPACITY> {
    /// Returns queued changes in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &TimedParameterChange> {
        self.entries[..self.len].iter().flatten()
    }

    /// Clears queued changes while retaining storage.
    pub fn clear(&mut self) {
        self.entries[..self.len].fill(None);
        self.len = 0;
    }

    /// Adds or replaces a normalized parameter value without allocating.
    ///
    /// The latest change for an existing id replaces its prior value, which preserves the final
    /// control value under pressure rather than consuming capacity with redundant automation.
    ///
    /// # Errors
    ///
    /// Returns [`QueueFull`] for a non-finite/out-of-range value or when no new id can fit.
    pub fn push_coalescing(&mut self, change: TimedParameterChange) -> Result<(), QueueFull> {
        if !(change.normalized.is_finite() && (0.0..=1.0).contains(&change.normalized)) {
            return Err(QueueFull);
        }
        if let Some(entry) = self.entries[..self.len]
            .iter_mut()
            .flatten()
            .find(|entry| entry.parameter_id == change.parameter_id)
        {
            *entry = change;
            return Ok(());
        }
        if self.len == CAPACITY {
            return Err(QueueFull);
        }
        self.entries[self.len] = Some(change);
        self.len += 1;
        Ok(())
    }
}

/// Returned when a fixed event/change queue has no remaining capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueFull;

impl fmt::Display for QueueFull {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("fixed-capacity queue is full")
    }
}

impl Error for QueueFull {}

/// Bit flags reported by a VST3 controller for a parameter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ParameterFlags(pub u32);

impl ParameterFlags {
    /// Parameter is automatable by the host.
    pub const CAN_AUTOMATE: u32 = 1 << 0;
    /// Parameter is read-only.
    pub const READ_ONLY: u32 = 1 << 1;
    /// Parameter is a bypass control.
    pub const BYPASS: u32 = 1 << 16;

    /// Returns whether a raw VST3 flag is present.
    #[must_use]
    pub const fn contains(self, flag: u32) -> bool {
        self.0 & flag != 0
    }
}

/// Complete metadata for one VST3 controller parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Vst3ParameterInfo {
    /// Stable VST3 parameter identifier.
    pub id: u32,
    /// Long display title.
    pub title: String,
    /// Short display title, if the controller supplies one.
    pub short_title: String,
    /// Unit string such as `Hz`, `dB`, or `%`.
    pub unit: String,
    /// Current normalized controller value.
    pub normalized: f64,
    /// Default normalized controller value.
    pub default_normalized: f64,
    /// Number of discrete intervals; zero represents continuous control.
    pub step_count: i32,
    /// Complete raw/normalized VST3 parameter flags.
    pub flags: ParameterFlags,
}

/// Read-only planar input passed to one plug-in process call.
pub struct PlanarAudioInput<'a> {
    channels: [&'a [f32]; 2],
    channel_count: u8,
}

impl<'a> PlanarAudioInput<'a> {
    /// Creates an input view with zero, one, or two channels.
    #[must_use]
    pub fn new(channels: [&'a [f32]; 2], channel_count: u8) -> Self {
        Self {
            channels,
            channel_count,
        }
    }

    /// Splits this view into its storage planes and active channel count.
    #[must_use]
    pub fn into_parts(self) -> ([&'a [f32]; 2], u8) {
        (self.channels, self.channel_count)
    }
}

/// Mutable planar output passed to one plug-in process call.
pub struct PlanarAudioOutput<'a> {
    channels: [&'a mut [f32]; 2],
    channel_count: u8,
}

impl<'a> PlanarAudioOutput<'a> {
    /// Creates an output view with one or two active channels.
    #[must_use]
    pub fn new(channels: [&'a mut [f32]; 2], channel_count: u8) -> Self {
        Self {
            channels,
            channel_count,
        }
    }

    /// Splits this view into its storage planes and active channel count.
    #[must_use]
    pub fn into_parts(self) -> ([&'a mut [f32]; 2], u8) {
        (self.channels, self.channel_count)
    }
}

/// One allocation-free process invocation supplied to a selected VST3 component.
pub struct PluginProcessBlock<'a> {
    /// Active frame count, always less than or equal to the prepared maximum.
    pub frames: usize,
    /// Planar input audio for the component.
    pub input: PlanarAudioInput<'a>,
    /// Planar output audio for the component.
    pub output: PlanarAudioOutput<'a>,
    /// Stereo sidechain planes, present exactly when the sidechain input is active.
    pub sidechain: Option<[&'a [f32]; 2]>,
    /// Fixed-capacity MIDI events for this block.
    pub midi: &'a BoundedMidiEvents<MAX_RACK_MIDI_EVENTS>,
    /// Fixed-capacity parameter changes for this block.
    pub parameter_changes: &'a BoundedParameterChanges<MAX_RACK_PARAMETER_CHANGES>,
}

/// Opaque VST3 state transport.
///
/// The high-level backend stores a complete, versioned component-and-controller snapshot in
/// `component` and leaves `controller` empty. A low-level backend may use separate raw streams.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Vst3StateStreams {
    /// Raw component state or a complete backend-owned state envelope.
    pub component: Vec<u8>,
    /// Separate raw controller state, if the backend stores it outside the envelope.
    pub controller: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo_topology() -> Vst3BusTopology {
        Vst3BusTopology {
            audio_inputs: vec![Vst3BusDescriptor::audio(BusRole::Main, 2)],
            audio_outputs: vec![Vst3BusDescriptor::audio(BusRole::Main, 2)],
            event_inputs: vec![Vst3BusDescriptor::event(BusRole::Main)],
            event_outputs: Vec::new(),
        }
    }

    #[test]
    fn auxiliary_buses_are_valid_only_after_one_main_bus() {
        let layout = MainBusLayout::new(2, 2, true).expect("valid stereo layout");
        let mut topology = stereo_topology();
        topology
            .audio_inputs
            .push(Vst3BusDescriptor::audio(BusRole::Auxiliary, 1));
        topology
            .audio_outputs
            .push(Vst3BusDescriptor::audio(BusRole::Auxiliary, 2));
        topology
            .event_inputs
            .push(Vst3BusDescriptor::event(BusRole::Auxiliary));
        topology
            .validate_fixed(layout)
            .expect("auxiliary buses are not routed");
        for roles in [
            [BusRole::Auxiliary, BusRole::Main],
            [BusRole::Main, BusRole::Main],
        ] {
            topology.event_inputs = roles.map(Vst3BusDescriptor::event).to_vec();
            assert_eq!(
                topology.validate_fixed(layout),
                Err(LayoutError::SidechainOrAuxiliaryBus {
                    direction: BusDirection::Input
                })
            );
        }
    }

    #[test]
    fn sidechain_layout_requires_a_stereo_first_auxiliary_input() {
        let main = MainBusLayout::new(2, 2, true).expect("valid stereo layout");
        let sidechain = MainBusLayout {
            sidechain_input: true,
            ..main
        };
        let mut topology = stereo_topology();
        assert_eq!(
            topology.validate_fixed(sidechain),
            Err(LayoutError::UnsupportedSidechain { channels: 0 })
        );
        topology
            .audio_inputs
            .push(Vst3BusDescriptor::audio(BusRole::Auxiliary, 1));
        assert_eq!(
            topology.validate_fixed(sidechain),
            Err(LayoutError::UnsupportedSidechain { channels: 1 })
        );
        topology.audio_inputs[1].channel_count = 2;
        topology
            .audio_inputs
            .push(Vst3BusDescriptor::audio(BusRole::Auxiliary, 6));
        assert!(topology.has_stereo_sidechain());
        topology
            .validate_fixed(sidechain)
            .expect("one stereo sidechain; later auxiliary buses stay inactive");
        topology
            .validate_fixed(main)
            .expect("an unrequested sidechain bus stays inactive");
    }

    #[test]
    fn note_off_replaces_continuous_event_when_queue_is_full() {
        let mut events = BoundedMidiEvents::<1>::default();
        events
            .push_preserving_note_off(TimedMidiMessage {
                message: MidiMessage::ControlChange {
                    channel: 0,
                    controller: 1,
                    value: 64,
                },
                sample_offset: 0,
            })
            .expect("initial event");
        events
            .push_preserving_note_off(TimedMidiMessage {
                message: MidiMessage::NoteOff {
                    channel: 0,
                    note: 60,
                    velocity: 0,
                },
                sample_offset: 4,
            })
            .expect("note off replaces controller");
        assert!(
            events
                .iter()
                .all(|event| matches!(event.message, MidiMessage::NoteOff { .. }))
        );
    }
}
