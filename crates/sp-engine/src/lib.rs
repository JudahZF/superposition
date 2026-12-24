//! Capacity-bounded, platform-neutral prepared graph contracts.
//!
//! Graph preparation happens before an audio block. `AudioThread::activate_block`
//! only moves a staged fixed-size graph into place and acknowledges the swap; it performs neither
//! allocation nor locking. The product mix path lives in [`realtime`]. The rack gate and each
//! rack's dry delay and fades come from `sp-rack-lane`, which Lambda shares.

mod realtime;

pub use realtime::{
    JOIN_FADE_FRAMES, MAX_DRY_DELAY_FRAMES, MAX_MIX_FRAMES, MIN_TRANSITION_FRAMES, MIX_CHANNELS,
    MixError, MixerLane, RackAudioSource, RackMeterSnapshot, RackSettings, RealtimeRackMixer,
    SidechainSources, WET_RECOVERY_BLOCKS, lane_permutation, permute_lanes, stereo_meter,
};

use sp_model::{
    ChannelLayout, MAX_RACKS, MAX_SLOTS_PER_RACK, PhysicalChannels, PluginSlot, RackChannelRoute,
    Session, SlotSidechain, ValidationError,
};
pub use sp_rack_lane::{FallbackReason, GateOutcome};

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
    /// Returns [`ValidationError`] when the model is invalid.
    ///
    /// # Panics
    ///
    /// Panics only if the model's validation accepts a reference that does not exist.
    pub fn compile(session: &Session) -> Result<Self, ValidationError> {
        session.validate_for_alpha()?;

        let mut graph = Self::empty();
        for (prepared, rack) in graph.racks.iter_mut().zip(&session.racks) {
            let route = session
                .rack_routes
                .get(&rack.id)
                .copied()
                .unwrap_or_else(|| {
                    // Without a route the source and the endpoint have the same layout.
                    let endpoint = session
                        .endpoints
                        .iter()
                        .find(|endpoint| endpoint.id == rack.endpoint_id)
                        .expect("validated endpoint reference");
                    let channels = default_physical_channels(&endpoint.layout);
                    RackChannelRoute {
                        input: Some(channels),
                        output: channels,
                    }
                });
            let mut slots = [None; MAX_SLOTS_PER_RACK];
            for (prepared, slot) in slots.iter_mut().zip(&rack.slots) {
                *prepared = Some(PreparedSlot {
                    sidechain: prepare_sidechain(session, slot),
                });
            }
            *prepared = Some(PreparedRack {
                source_layout: route.input.unwrap_or(route.output).into(),
                endpoint_layout: route.output.into(),
                input_channels: route.input,
                output_channels: route.output,
                slots,
                slot_count: rack.slots.len(),
            });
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
fn prepare_sidechain(session: &Session, slot: &PluginSlot) -> Option<PreparedSidechain> {
    Some(match slot.sidechain.as_ref()? {
        SlotSidechain::PhysicalInput(PhysicalChannels::Stereo { left, right }) => {
            PreparedSidechain::PhysicalInput {
                left: *left,
                right: *right,
            }
        }
        SlotSidechain::PhysicalInput(PhysicalChannels::Mono { .. }) => {
            unreachable!("validated sidechain inputs are stereo pairs")
        }
        SlotSidechain::RackOutput(source) => PreparedSidechain::RackOutput(
            session
                .racks
                .iter()
                .position(|rack| rack.id == *source)
                .expect("validated sidechain rack reference"),
        ),
    })
}

fn default_physical_channels(layout: &ChannelLayout) -> PhysicalChannels {
    match layout {
        ChannelLayout::Mono => PhysicalChannels::Mono { channel: 0 },
        ChannelLayout::Stereo => PhysicalChannels::Stereo { left: 0, right: 1 },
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
    source_layout: PreparedChannelLayout,
    endpoint_layout: PreparedChannelLayout,
    input_channels: Option<PhysicalChannels>,
    output_channels: PhysicalChannels,
    slots: [Option<PreparedSlot>; MAX_SLOTS_PER_RACK],
    slot_count: usize,
}

impl PreparedRack {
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
    sidechain: Option<PreparedSidechain>,
}

impl PreparedSlot {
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

impl From<PhysicalChannels> for PreparedChannelLayout {
    fn from(channels: PhysicalChannels) -> Self {
        match channels {
            PhysicalChannels::Mono { .. } => Self::Mono,
            PhysicalChannels::Stereo { .. } => Self::Stereo,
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
mod tests {
    use super::{
        FallbackAudio, FallbackReason, GateOutcome, GraphArena, LiveBlockPlanner, PreparedGraph,
        RackBlockAction,
    };

    #[test]
    fn audio_thread_acknowledges_only_block_boundary_swaps() {
        let mut arena = GraphArena::new(PreparedGraph::empty());
        let request = arena.stage(PreparedGraph::empty());

        let first_block = arena.activate_audio_thread().activate_block();
        assert_eq!(
            first_block.acknowledgement().unwrap().generation,
            request.generation
        );

        let second_block = arena.activate_audio_thread().activate_block();
        assert!(second_block.acknowledgement().is_none());
        assert_eq!(second_block.active_generation(), request.generation);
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
