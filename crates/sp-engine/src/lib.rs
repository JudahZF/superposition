//! Capacity-bounded, platform-neutral prepared graph contracts.
//!
//! Graph preparation happens before an audio block. `AudioThread::activate_block`
//! only moves a staged fixed-size graph into place and acknowledges the swap; it performs neither
//! allocation nor locking. The product mix path lives in [`realtime`]. The rack gate and each
//! rack's dry delay and fades come from `sp-rack-lane`, which Lambda shares.

mod realtime;

pub use realtime::{
    JOIN_FADE_FRAMES, MAX_DRY_DELAY_FRAMES, MAX_MIX_FRAMES, MAX_TRANSITION_FRAMES,
    MIN_TRANSITION_FRAMES, MIX_CHANNELS, MixError, MixerLane, RackAudioSource, RackMeterSnapshot,
    RackSettings, RealtimeRackMixer, SidechainSources, WET_RECOVERY_BLOCKS, lane_permutation,
    permute_lanes, stereo_meter,
};

use sp_model::{
    ChannelLayout, EntityKind, MAX_RACKS, MAX_SLOTS_PER_RACK, PhysicalChannels, PluginSlot,
    RackChannelRoute, RackTopology, Session, SlotSidechain, ValidationError,
};
pub use sp_rack_lane::{FallbackReason, GateOutcome, RackGate, RackGateState, WorkerObservation};
use thiserror::Error;

/// A fixed-capacity graph prepared from a valid session model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedGraph {
    racks: [Option<PreparedRack>; MAX_RACKS],
    rack_count: u8,
}

impl PreparedGraph {
    /// Compiles a model into a graph that needs no dynamic storage at activation.
    ///
    /// # Errors
    ///
    /// Returns [`PrepareError`] when the model violates a capacity or validation
    /// contract, or requests a topology or channel layout the engine does not support.
    pub fn compile(session: &Session) -> Result<Self, PrepareError> {
        if session.racks.len() > MAX_RACKS {
            return Err(PrepareError::TooManyRacks {
                found: session.racks.len(),
                capacity: MAX_RACKS,
            });
        }
        for (rack_index, rack) in session.racks.iter().enumerate() {
            if rack.slots.len() > MAX_SLOTS_PER_RACK {
                return Err(PrepareError::TooManySlots {
                    rack_index,
                    found: rack.slots.len(),
                    capacity: MAX_SLOTS_PER_RACK,
                });
            }
        }
        session
            .validate_for_alpha()
            .map_err(PrepareError::InvalidSession)?;

        let mut graph = Self::empty();
        for (rack_index, rack) in session.racks.iter().enumerate() {
            if rack.topology != RackTopology::Serial {
                return Err(PrepareError::UnsupportedTopology {
                    rack_index,
                    topology: rack.topology,
                });
            }

            let source = session
                .sources
                .iter()
                .position(|source| source.id == rack.source_id)
                .ok_or_else(|| {
                    PrepareError::InvalidSession(ValidationError::UnknownReference {
                        owner: EntityKind::Rack,
                        reference: EntityKind::Source,
                        id: rack.source_id.0.clone(),
                    })
                })?;
            let endpoint = session
                .endpoints
                .iter()
                .position(|endpoint| endpoint.id == rack.endpoint_id)
                .ok_or_else(|| {
                    PrepareError::InvalidSession(ValidationError::UnknownReference {
                        owner: EntityKind::Rack,
                        reference: EntityKind::Endpoint,
                        id: rack.endpoint_id.0.clone(),
                    })
                })?;
            let route = session.rack_routes.get(&rack.id).copied();
            let input_channels = route.map_or_else(
                || Some(default_physical_channels(&session.sources[source].layout)),
                |route| route.input,
            );
            let output_channels = route.map_or_else(
                || default_physical_channels(&session.endpoints[endpoint].layout),
                |route| route.output,
            );
            let input_layout =
                input_channels.map_or_else(|| output_channels.layout(), PhysicalChannels::layout);
            let source_layout = PreparedChannelLayout::try_from(&input_layout)
                .map_err(|layout| PrepareError::UnsupportedChannelLayout { rack_index, layout })?;
            let endpoint_layout = PreparedChannelLayout::try_from(&output_channels.layout())
                .map_err(|layout| PrepareError::UnsupportedChannelLayout { rack_index, layout })?;
            if route.is_none() && source_layout != endpoint_layout {
                return Err(PrepareError::MismatchedChannelLayouts {
                    rack_index,
                    source_layout,
                    endpoint_layout,
                });
            }
            let conversion = PreparedChannelConversion::between(source_layout, endpoint_layout);

            let mut prepared = PreparedRack::new(
                source,
                endpoint,
                source_layout,
                endpoint_layout,
                conversion,
                RackChannelRoute {
                    input: input_channels,
                    output: output_channels,
                },
                &rack.slots,
            );
            for (slot, model_slot) in prepared.slots.iter_mut().flatten().zip(&rack.slots) {
                slot.sidechain = prepare_sidechain(session, model_slot)?;
            }
            graph.racks[rack_index] = Some(prepared);
            graph.rack_count += 1;
        }
        Ok(graph)
    }

    /// Returns an empty graph with all fixed-capacity storage initialized.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            racks: [None; MAX_RACKS],
            rack_count: 0,
        }
    }

    /// Returns the number of active racks.
    #[must_use]
    pub const fn rack_count(&self) -> usize {
        self.rack_count as usize
    }

    /// Returns a prepared rack by its model ordering index.
    #[must_use]
    pub fn rack(&self, index: usize) -> Option<&PreparedRack> {
        self.racks.get(index).and_then(Option::as_ref)
    }
}

/// Resolves a slot's sidechain source to fixed callback data. Rack sources become graph positions.
fn prepare_sidechain(
    session: &Session,
    slot: &PluginSlot,
) -> Result<Option<PreparedSidechain>, PrepareError> {
    match &slot.sidechain {
        None => Ok(None),
        Some(SlotSidechain::PhysicalInput(PhysicalChannels::Stereo { left, right })) => {
            Ok(Some(PreparedSidechain::PhysicalInput {
                left: *left,
                right: *right,
            }))
        }
        Some(SlotSidechain::PhysicalInput(PhysicalChannels::Mono { .. })) => Err(
            PrepareError::InvalidSession(ValidationError::MonoSidechain {
                slot_id: slot.id.0.clone(),
            }),
        ),
        Some(SlotSidechain::RackOutput(source)) => session
            .racks
            .iter()
            .position(|rack| rack.id == *source)
            .map(|index| Some(PreparedSidechain::RackOutput(index)))
            .ok_or_else(|| {
                PrepareError::InvalidSession(ValidationError::UnknownReference {
                    owner: EntityKind::PluginSlot,
                    reference: EntityKind::Rack,
                    id: source.0.clone(),
                })
            }),
    }
}

fn default_physical_channels(layout: &ChannelLayout) -> PhysicalChannels {
    match layout {
        ChannelLayout::Mono => PhysicalChannels::Mono { channel: 0 },
        ChannelLayout::Stereo | ChannelLayout::Discrete { .. } => {
            PhysicalChannels::Stereo { left: 0, right: 1 }
        }
    }
}

impl Default for PreparedGraph {
    fn default() -> Self {
        Self::empty()
    }
}

/// A fixed-capacity prepared rack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedRack {
    source_index: usize,
    endpoint_index: usize,
    source_layout: PreparedChannelLayout,
    endpoint_layout: PreparedChannelLayout,
    conversion: PreparedChannelConversion,
    input_channels: Option<PhysicalChannels>,
    output_channels: PhysicalChannels,
    fallback: PreparedFallbackRoute,
    slots: [Option<PreparedSlot>; MAX_SLOTS_PER_RACK],
    slot_count: usize,
}

impl PreparedRack {
    fn new(
        source_index: usize,
        endpoint_index: usize,
        source_layout: PreparedChannelLayout,
        endpoint_layout: PreparedChannelLayout,
        conversion: PreparedChannelConversion,
        route: RackChannelRoute,
        model_slots: &[PluginSlot],
    ) -> Self {
        let mut slots = [None; MAX_SLOTS_PER_RACK];
        let mut index = 0;
        while index < model_slots.len() {
            slots[index] = Some(PreparedSlot {
                parameter_count: model_slots[index].parameters.values.len(),
                sidechain: None,
            });
            index += 1;
        }
        Self {
            source_index,
            endpoint_index,
            source_layout,
            endpoint_layout,
            conversion,
            input_channels: route.input,
            output_channels: route.output,
            fallback: PreparedFallbackRoute::DelayedDry,
            slots,
            slot_count: model_slots.len(),
        }
    }

    /// Returns this rack's source position in `Session::sources`.
    #[must_use]
    pub const fn source_index(&self) -> usize {
        self.source_index
    }

    /// Returns this rack's endpoint position in `Session::endpoints`.
    #[must_use]
    pub const fn endpoint_index(&self) -> usize {
        self.endpoint_index
    }

    /// Returns this rack's output layout. This is retained as the legacy route layout accessor.
    #[must_use]
    pub const fn layout(&self) -> PreparedChannelLayout {
        self.endpoint_layout
    }

    /// Returns the source layout accepted by this route.
    #[must_use]
    pub const fn source_layout(&self) -> PreparedChannelLayout {
        self.source_layout
    }

    /// Returns the endpoint layout emitted by this route.
    #[must_use]
    pub const fn endpoint_layout(&self) -> PreparedChannelLayout {
        self.endpoint_layout
    }

    /// Returns the explicit source-to-endpoint conversion selected at preparation time.
    #[must_use]
    pub const fn conversion(&self) -> PreparedChannelConversion {
        self.conversion
    }

    /// Returns selected zero-based input channels, or `None` for an instrument rack.
    #[must_use]
    pub const fn input_channels(&self) -> Option<PhysicalChannels> {
        self.input_channels
    }

    /// Returns selected zero-based output channels.
    #[must_use]
    pub const fn output_channels(&self) -> PhysicalChannels {
        self.output_channels
    }

    /// Returns the deterministic fallback route for this rack.
    #[must_use]
    pub const fn fallback(&self) -> PreparedFallbackRoute {
        self.fallback
    }

    /// Returns the number of prepared slots.
    #[must_use]
    pub const fn slot_count(&self) -> usize {
        self.slot_count
    }

    /// Returns a prepared slot by its model ordering index.
    #[must_use]
    pub fn slot(&self, index: usize) -> Option<&PreparedSlot> {
        self.slots.get(index).and_then(Option::as_ref)
    }
}

/// Fixed metadata retained for a prepared plug-in slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreparedSlot {
    parameter_count: usize,
    sidechain: Option<PreparedSidechain>,
}

impl PreparedSlot {
    /// Returns the number of persisted normalized parameters for this slot.
    #[must_use]
    pub const fn parameter_count(&self) -> usize {
        self.parameter_count
    }

    /// Returns where this slot's sidechain audio comes from, if it has one.
    #[must_use]
    pub const fn sidechain(&self) -> Option<PreparedSidechain> {
        self.sidechain
    }
}

/// A slot's sidechain source, resolved when the graph is prepared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedSidechain {
    /// Two zero-based channels of the callback input, copied in the same block.
    PhysicalInput {
        /// Left input channel.
        left: u8,
        /// Right input channel.
        right: u8,
    },
    /// The post-fader output of the rack at this graph position, one block late.
    RackOutput(usize),
}

/// Channel layouts that the graph executor can activate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedChannelLayout {
    /// One discrete channel.
    Mono,
    /// Two discrete channels.
    Stereo,
}

/// Explicit conversion applied by a prepared route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedChannelConversion {
    /// Source and endpoint have the same channel count.
    Direct,
    /// Duplicate the mono source to both stereo destination channels.
    MonoToStereo,
    /// Mix stereo source channels equally into the mono destination channel.
    StereoToMono,
}

impl PreparedChannelConversion {
    const fn between(source: PreparedChannelLayout, endpoint: PreparedChannelLayout) -> Self {
        match (source, endpoint) {
            (PreparedChannelLayout::Mono, PreparedChannelLayout::Mono)
            | (PreparedChannelLayout::Stereo, PreparedChannelLayout::Stereo) => Self::Direct,
            (PreparedChannelLayout::Mono, PreparedChannelLayout::Stereo) => Self::MonoToStereo,
            (PreparedChannelLayout::Stereo, PreparedChannelLayout::Mono) => Self::StereoToMono,
        }
    }
}

/// Deterministic fallback route available without worker audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreparedFallbackRoute {
    /// Use latency-matched source input through the prepared channel conversion.
    DelayedDry,
    /// Use silence when an effect-style dry path is unavailable.
    Silence,
}

impl TryFrom<&ChannelLayout> for PreparedChannelLayout {
    type Error = ChannelLayout;

    fn try_from(layout: &ChannelLayout) -> Result<Self, Self::Error> {
        match layout {
            ChannelLayout::Mono => Ok(Self::Mono),
            ChannelLayout::Stereo => Ok(Self::Stereo),
            unsupported @ ChannelLayout::Discrete { .. } => Err(unsupported.clone()),
        }
    }
}

/// A two-buffer graph arena.
///
/// Preparation and staging are control-thread work. An `AudioThread` has an
/// exclusive mutable borrow of this arena while it activates a block, so its
/// activation operation cannot lock or allocate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphArena {
    active: StagedGraph,
    staged: Option<StagedGraph>,
    next_generation: u64,
}

impl GraphArena {
    /// Creates an arena whose first graph is already active.
    #[must_use]
    pub const fn new(initial: PreparedGraph) -> Self {
        Self {
            active: StagedGraph {
                graph: initial,
                generation: GraphGeneration(0),
            },
            staged: None,
            next_generation: 1,
        }
    }

    /// Moves a prepared graph into the preallocated pending position.
    ///
    /// Replacing an unacknowledged pending graph is intentional: only the most
    /// recent complete graph is relevant at the next block boundary.
    pub fn stage(&mut self, graph: PreparedGraph) -> GraphSwapRequest {
        let generation = GraphGeneration(self.next_generation);
        self.next_generation = self.next_generation.wrapping_add(1);
        self.staged = Some(StagedGraph { graph, generation });
        GraphSwapRequest { generation }
    }

    /// Borrows the arena as the contract used by the audio thread for a block.
    pub fn activate_audio_thread(&mut self) -> AudioThread<'_> {
        AudioThread { arena: self }
    }

    /// Returns the current active graph outside an audio activation.
    #[must_use]
    pub const fn active_graph(&self) -> &PreparedGraph {
        &self.active.graph
    }

    /// Returns the graph that the next block will use.
    #[must_use]
    pub fn prepared_graph(&self) -> &PreparedGraph {
        self.staged
            .as_ref()
            .map_or(&self.active.graph, |staged| &staged.graph)
    }

    /// Returns the current active graph generation.
    #[must_use]
    pub const fn active_generation(&self) -> GraphGeneration {
        self.active.generation
    }
}

/// A request to activate a staged graph at the next block boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphSwapRequest {
    /// Generation that will be acknowledged when the swap occurs.
    pub generation: GraphGeneration,
}

/// Monotonic identifier assigned to a staged graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GraphGeneration(pub u64);

/// An exclusive audio-thread view of a graph arena.
///
/// This type does not execute DSP. It provides the allocation-free,
/// lock-free block-boundary graph activation contract that a later audio layer
/// will use before processing a block.
pub struct AudioThread<'arena> {
    arena: &'arena mut GraphArena,
}

impl AudioThread<'_> {
    /// Activates the latest staged graph at a block boundary and reports it. The activated
    /// graph is then [`GraphArena::active_graph`].
    ///
    /// This method only moves a staged graph into the active position. It performs no heap
    /// allocation, acquires no lock, and copies no graph when nothing was staged.
    #[must_use]
    pub fn activate_block(&mut self) -> BlockActivation {
        let acknowledgement = if let Some(staged) = &self.arena.staged {
            let generation = staged.generation;
            self.arena.active = *staged;
            self.arena.staged = None;
            Some(GraphSwapAcknowledgement { generation })
        } else {
            None
        };
        BlockActivation {
            active_generation: self.arena.active.generation,
            acknowledgement,
        }
    }
}

/// The outcome of one block-boundary graph activation. It does not hold the graph (about
/// 15 KB), so the audio thread never copies the graph to report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockActivation {
    active_generation: GraphGeneration,
    acknowledgement: Option<GraphSwapAcknowledgement>,
}

impl BlockActivation {
    /// Returns the active generation for this block.
    #[must_use]
    pub const fn active_generation(&self) -> GraphGeneration {
        self.active_generation
    }

    /// Returns an acknowledgement only when this block swapped a graph.
    #[must_use]
    pub const fn acknowledgement(&self) -> Option<GraphSwapAcknowledgement> {
        self.acknowledgement
    }
}

/// Proof that a particular staged graph became active at a block boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphSwapAcknowledgement {
    /// Generation that was made active.
    pub generation: GraphGeneration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StagedGraph {
    graph: PreparedGraph,
    generation: GraphGeneration,
}

/// Reasons a model cannot become a prepared graph.
#[derive(Clone, Debug, Error, PartialEq)]
pub enum PrepareError {
    /// The session exceeded the graph's rack bound.
    #[error("session has {found} racks; prepared graphs support at most {capacity}")]
    TooManyRacks {
        /// Racks present in the input.
        found: usize,
        /// Maximum number of racks supported by the graph.
        capacity: usize,
    },
    /// A rack exceeded the graph's slot bound.
    #[error("rack at index {rack_index} has {found} slots; maximum is {capacity}")]
    TooManySlots {
        /// Rack position in the session.
        rack_index: usize,
        /// Slots present in the input.
        found: usize,
        /// Maximum number of slots supported by the graph.
        capacity: usize,
    },
    /// The platform-neutral model itself is invalid.
    #[error("invalid session model: {0}")]
    InvalidSession(ValidationError),
    /// The graph executor does not implement the requested rack topology.
    #[error("rack at index {rack_index} requests unsupported topology {topology:?}")]
    UnsupportedTopology {
        /// Rack position in the session.
        rack_index: usize,
        /// Requested topology.
        topology: RackTopology,
    },
    /// The graph executor does not implement the requested channel layout.
    #[error("rack at index {rack_index} uses unsupported channel layout {layout:?}")]
    UnsupportedChannelLayout {
        /// Rack position in the session.
        rack_index: usize,
        /// Unsupported layout.
        layout: ChannelLayout,
    },
    /// Rack source and endpoint do not share a supported layout.
    #[error(
        "rack at index {rack_index} connects {source_layout:?} source channels to {endpoint_layout:?} endpoint channels"
    )]
    MismatchedChannelLayouts {
        /// Rack position in the session.
        rack_index: usize,
        /// Prepared source layout.
        source_layout: PreparedChannelLayout,
        /// Prepared endpoint layout.
        endpoint_layout: PreparedChannelLayout,
    },
}

/// Fixed-capacity dry delay used when a failed rack falls back to delayed input.
///
/// Storage is owned by the caller. This type only advances indexes and copies samples; it
/// never allocates.
#[derive(Debug)]
pub struct DryDelayLine<'a> {
    storage: &'a mut [f32],
    channels: usize,
    write_frame: usize,
    delay_frames: usize,
    capacity_frames: usize,
}

impl<'a> DryDelayLine<'a> {
    /// Borrows preallocated interleaved storage for a fixed delay.
    ///
    /// # Errors
    ///
    /// Returns [`DryDelayError`] when the geometry cannot represent the delay.
    pub fn new(
        storage: &'a mut [f32],
        channels: usize,
        delay_frames: usize,
    ) -> Result<Self, DryDelayError> {
        if channels == 0 {
            return Err(DryDelayError::ZeroChannels);
        }
        let capacity_frames = storage.len() / channels;
        if capacity_frames == 0 {
            return Err(DryDelayError::EmptyStorage);
        }
        if delay_frames >= capacity_frames {
            return Err(DryDelayError::DelayExceedsCapacity {
                delay_frames,
                capacity_frames,
            });
        }
        storage.fill(0.0);
        Ok(Self {
            storage,
            channels,
            write_frame: 0,
            delay_frames,
            capacity_frames,
        })
    }

    /// Writes `input` and reads the delayed frames into `output`.
    ///
    /// `input` and `output` must contain `frames * channels` interleaved samples.
    ///
    /// # Errors
    ///
    /// Returns [`DryDelayError::BufferLength`] when either slice length is wrong.
    pub fn process_interleaved(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        frames: usize,
    ) -> Result<(), DryDelayError> {
        let samples = frames
            .checked_mul(self.channels)
            .ok_or(DryDelayError::BufferLength)?;
        if input.len() != samples || output.len() != samples {
            return Err(DryDelayError::BufferLength);
        }
        for frame in 0..frames {
            let read_frame = self
                .write_frame
                .wrapping_add(self.capacity_frames - self.delay_frames)
                % self.capacity_frames;
            for channel in 0..self.channels {
                let input_index = frame * self.channels + channel;
                let write_index = self.write_frame * self.channels + channel;
                let read_index = read_frame * self.channels + channel;
                output[input_index] = self.storage[read_index];
                self.storage[write_index] = input[input_index];
            }
            self.write_frame += 1;
            if self.write_frame == self.capacity_frames {
                self.write_frame = 0;
            }
        }
        Ok(())
    }
}

/// Errors constructing or running a [`DryDelayLine`].
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
pub enum DryDelayError {
    /// Channel count must be nonzero.
    #[error("dry delay requires a nonzero channel count")]
    ZeroChannels,
    /// Storage must hold at least one frame.
    #[error("dry delay storage is empty")]
    EmptyStorage,
    /// Delay must be strictly less than storage capacity.
    #[error("delay of {delay_frames} frames exceeds storage capacity {capacity_frames}")]
    DelayExceedsCapacity {
        /// Requested delay.
        delay_frames: usize,
        /// Available frames in storage.
        capacity_frames: usize,
    },
    /// Input/output slice length does not match frames × channels.
    #[error("dry delay buffer length does not match frames and channels")]
    BufferLength,
}

/// Per-rack decision produced while driving gates for one audio block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RackBlockAction {
    /// The rack may publish a new shared-memory request.
    Dispatch,
    /// The rack is still waiting for a previously published ticket.
    AwaitCompletion,
    /// The worker result for the live ticket was accepted.
    AcceptWorkerResult,
    /// The rack must render deterministic fallback for this block.
    UseFallback(FallbackAudio),
}

/// Allocation-free planner that maps gate outcomes onto block actions.
#[derive(Debug)]
pub struct LiveBlockPlanner {
    dry_delay_available: [bool; MAX_RACKS],
}

impl Default for LiveBlockPlanner {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveBlockPlanner {
    /// Creates a planner with no dry-delay paths enabled.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            dry_delay_available: [false; MAX_RACKS],
        }
    }

    /// Records whether rack `index` may fall back to delayed dry audio.
    pub fn set_dry_delay_available(&mut self, index: usize, available: bool) {
        if let Some(slot) = self.dry_delay_available.get_mut(index) {
            *slot = available;
        }
    }

    /// Returns whether rack `index` may fall back to delayed dry audio.
    #[must_use]
    pub fn dry_delay_available(&self, index: usize) -> bool {
        self.dry_delay_available
            .get(index)
            .copied()
            .unwrap_or(false)
    }

    /// Interprets one gate outcome for rack `index`.
    #[must_use]
    pub fn action_for(&self, index: usize, outcome: GateOutcome) -> RackBlockAction {
        match outcome {
            GateOutcome::DispatchAllowed => RackBlockAction::Dispatch,
            GateOutcome::Awaiting => RackBlockAction::AwaitCompletion,
            GateOutcome::WorkerResultAccepted => RackBlockAction::AcceptWorkerResult,
            GateOutcome::UseFallback(reason) => {
                let dry_delay = self
                    .dry_delay_available
                    .get(index)
                    .copied()
                    .unwrap_or(false);
                RackBlockAction::UseFallback(FallbackAudio::for_reason(reason, dry_delay))
            }
        }
    }
}

/// Selects the deterministic fallback buffer for a closed rack gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FallbackAudio {
    /// Silence (instruments / incompatible topologies).
    Silence,
    /// Delayed dry input when the rack topology matches an effect path.
    DelayedDry,
}

impl FallbackAudio {
    /// Chooses fallback audio from the closed-gate reason and whether dry delay is available.
    #[must_use]
    pub const fn for_reason(reason: FallbackReason, dry_delay_available: bool) -> Self {
        match reason {
            FallbackReason::DeadlineMiss
            | FallbackReason::WorkerExited
            | FallbackReason::MalformedCompletion
            | FallbackReason::StaleCompletion
            | FallbackReason::InvalidProtocolState
                if dry_delay_available =>
            {
                Self::DelayedDry
            }
            _ => Self::Silence,
        }
    }
}

#[cfg(test)]
mod dry_delay_tests {
    use super::{
        DryDelayError, DryDelayLine, FallbackAudio, FallbackReason, GateOutcome, LiveBlockPlanner,
        RackBlockAction,
    };

    #[test]
    fn delayed_dry_reads_prior_input() {
        let mut storage = [0.0_f32; 8];
        let mut delay = DryDelayLine::new(&mut storage, 2, 1).unwrap();
        let input = [0.5, -0.5, 1.0, -1.0];
        let mut output = [0.0; 4];
        delay
            .process_interleaved(&input[..2], &mut output[..2], 1)
            .unwrap();
        assert_eq!(&output[..2], &[0.0, 0.0]);
        delay
            .process_interleaved(&input[2..], &mut output[2..], 1)
            .unwrap();
        assert_eq!(&output[2..], &[0.5, -0.5]);
    }

    #[test]
    fn rejects_delay_equal_to_capacity() {
        let mut storage = [0.0_f32; 4];
        assert_eq!(
            DryDelayLine::new(&mut storage, 2, 2).unwrap_err(),
            DryDelayError::DelayExceedsCapacity {
                delay_frames: 2,
                capacity_frames: 2
            }
        );
    }

    #[test]
    fn fallback_prefers_delayed_dry_when_available() {
        assert_eq!(
            FallbackAudio::for_reason(FallbackReason::DeadlineMiss, true),
            FallbackAudio::DelayedDry
        );
        assert_eq!(
            FallbackAudio::for_reason(FallbackReason::DeadlineMiss, false),
            FallbackAudio::Silence
        );
    }

    #[test]
    fn live_block_planner_maps_gate_outcomes() {
        let mut planner = LiveBlockPlanner::new();
        planner.set_dry_delay_available(0, true);
        assert_eq!(
            planner.action_for(0, GateOutcome::DispatchAllowed),
            RackBlockAction::Dispatch
        );
        assert_eq!(
            planner.action_for(0, GateOutcome::UseFallback(FallbackReason::DeadlineMiss)),
            RackBlockAction::UseFallback(FallbackAudio::DelayedDry)
        );
        assert_eq!(
            planner.action_for(1, GateOutcome::UseFallback(FallbackReason::DeadlineMiss)),
            RackBlockAction::UseFallback(FallbackAudio::Silence)
        );
    }
}
