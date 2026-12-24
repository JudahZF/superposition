//! The rack gate: one live ticket per lane, and deterministic fallback after a failure.

use sp_shared_memory::{BlockTicket, ProtocolError};

/// Allocation-free state for one rack's real-time worker gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RackGateState {
    /// The rack may publish its next request.
    Open,
    /// The rack is waiting for exactly one published ticket.
    Awaiting {
        /// Ticket whose completion may be accepted.
        ticket: BlockTicket,
        /// Host block index which published the request.
        dispatch_block: u64,
    },
    /// The rack is latched to deterministic fallback until its worker and bank are replaced.
    Closed {
        /// Failure which closed the gate.
        reason: FallbackReason,
        /// Host block index which observed the failure.
        closed_block: u64,
    },
}

/// One nonblocking observation supplied to a [`RackGate`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerObservation {
    /// No matching completion was visible during this bounded observation.
    Pending,
    /// A completion was validated and consumed for the supplied ticket.
    Completed(BlockTicket),
    /// Shared protocol validation rejected the worker result.
    ProtocolFault(ProtocolError),
}

/// Rack-local reasons for selecting deterministic fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FallbackReason {
    /// The expected completion was absent at its deadline.
    DeadlineMiss,
    /// Completion metadata exceeded a fixed protocol capacity.
    MalformedCompletion,
    /// A completion generation or sequence did not match the live request.
    StaleCompletion,
    /// The protocol reported another invalid state or ownership transition.
    InvalidProtocolState,
    /// A previous request was still pending when a new dispatch was attempted.
    SlotUnavailable,
}

/// Result of one bounded gate operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GateOutcome {
    /// A request was accepted as the rack's single live ticket.
    DispatchAllowed,
    /// No completion was visible; the caller may continue the block without waiting.
    Awaiting,
    /// The expected worker result was accepted exactly once.
    WorkerResultAccepted,
    /// The rack must render its configured fallback for this and later blocks.
    UseFallback(FallbackReason),
}

/// Deterministic, nonblocking state machine for one isolated rack worker.
///
/// The gate accepts at most one live ticket. A missed deadline or a protocol fault
/// closes only this rack and permanently rejects late results. Reopening requires an
/// explicit control-thread reset after the old worker is reaped and a fresh bank is
/// installed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RackGate {
    state: RackGateState,
}

impl RackGate {
    /// Creates an open gate with no live request.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: RackGateState::Open,
        }
    }

    /// Returns the current fixed-size gate state.
    #[must_use]
    pub const fn state(self) -> RackGateState {
        self.state
    }

    /// Records one published ticket without waiting for its completion.
    #[must_use]
    pub fn dispatch(&mut self, ticket: BlockTicket, block_index: u64) -> GateOutcome {
        match self.state {
            RackGateState::Open if ticket.is_valid() => {
                self.state = RackGateState::Awaiting {
                    ticket,
                    dispatch_block: block_index,
                };
                GateOutcome::DispatchAllowed
            }
            RackGateState::Open => self.close(FallbackReason::InvalidProtocolState, block_index),
            RackGateState::Awaiting { .. } => {
                self.close(FallbackReason::SlotUnavailable, block_index)
            }
            RackGateState::Closed { reason, .. } => GateOutcome::UseFallback(reason),
        }
    }

    /// Applies one bounded worker observation to the live ticket.
    #[must_use]
    pub fn observe(&mut self, observation: WorkerObservation, block_index: u64) -> GateOutcome {
        match self.state {
            RackGateState::Closed { reason, .. } => GateOutcome::UseFallback(reason),
            RackGateState::Open => self.close(FallbackReason::InvalidProtocolState, block_index),
            RackGateState::Awaiting { ticket, .. } => match observation {
                WorkerObservation::Pending => GateOutcome::Awaiting,
                WorkerObservation::Completed(completed) if completed == ticket => {
                    self.state = RackGateState::Open;
                    GateOutcome::WorkerResultAccepted
                }
                WorkerObservation::Completed(_) => {
                    self.close(FallbackReason::StaleCompletion, block_index)
                }
                WorkerObservation::ProtocolFault(error) => {
                    self.close(fallback_reason(error), block_index)
                }
            },
        }
    }

    /// Closes this rack at a missed deadline: the abandoned slot cannot be reused, so the rack
    /// stays latched to fallback until the control plane replaces its worker and bank.
    #[must_use]
    pub fn deadline_expired(&mut self, block_index: u64) -> GateOutcome {
        match self.state {
            RackGateState::Closed { reason, .. } => GateOutcome::UseFallback(reason),
            RackGateState::Awaiting { .. } => self.close(FallbackReason::DeadlineMiss, block_index),
            RackGateState::Open => self.close(FallbackReason::InvalidProtocolState, block_index),
        }
    }

    /// Reopens the gate after the control plane installs a fresh worker and bank.
    pub fn reset_after_replacement(&mut self) {
        self.state = RackGateState::Open;
    }

    fn close(&mut self, reason: FallbackReason, block_index: u64) -> GateOutcome {
        self.state = RackGateState::Closed {
            reason,
            closed_block: block_index,
        };
        GateOutcome::UseFallback(reason)
    }
}

impl Default for RackGate {
    fn default() -> Self {
        Self::new()
    }
}

const fn fallback_reason(error: ProtocolError) -> FallbackReason {
    match error {
        ProtocolError::MalformedCompletion => FallbackReason::MalformedCompletion,
        ProtocolError::StaleTicket | ProtocolError::StaleCompletion => {
            FallbackReason::StaleCompletion
        }
        ProtocolError::InvalidState
        | ProtocolError::InvalidRequest
        | ProtocolError::InvalidTicket
        | ProtocolError::InvalidTimestamp
        | ProtocolError::InvalidOwner
        | ProtocolError::UnexpectedState
        | ProtocolError::Owned
        | ProtocolError::NotOwner => FallbackReason::InvalidProtocolState,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: BlockTicket = BlockTicket {
        generation: 3,
        sequence: 1,
    };

    #[test]
    fn accepts_one_matching_completion_then_reopens() {
        let mut gate = RackGate::new();
        assert_eq!(gate.dispatch(FIRST, 10), GateOutcome::DispatchAllowed);
        assert_eq!(
            gate.state(),
            RackGateState::Awaiting {
                ticket: FIRST,
                dispatch_block: 10,
            }
        );
        assert_eq!(
            gate.observe(WorkerObservation::Pending, 11),
            GateOutcome::Awaiting
        );
        assert_eq!(
            gate.observe(WorkerObservation::Completed(FIRST), 11),
            GateOutcome::WorkerResultAccepted
        );
        assert_eq!(gate.state(), RackGateState::Open);
        let second = BlockTicket {
            sequence: 2,
            ..FIRST
        };
        assert_eq!(gate.dispatch(second, 12), GateOutcome::DispatchAllowed);
    }

    #[test]
    fn faults_and_misses_stay_closed_until_explicit_replacement() {
        let mut gate = RackGate::new();
        assert_eq!(gate.dispatch(FIRST, 30), GateOutcome::DispatchAllowed);
        assert_eq!(
            gate.observe(
                WorkerObservation::ProtocolFault(ProtocolError::MalformedCompletion),
                31,
            ),
            GateOutcome::UseFallback(FallbackReason::MalformedCompletion)
        );
        assert_eq!(
            gate.deadline_expired(32),
            GateOutcome::UseFallback(FallbackReason::MalformedCompletion)
        );

        gate.reset_after_replacement();
        assert_eq!(gate.state(), RackGateState::Open);
        assert_eq!(gate.dispatch(FIRST, 33), GateOutcome::DispatchAllowed);
        assert_eq!(
            gate.deadline_expired(34),
            GateOutcome::UseFallback(FallbackReason::DeadlineMiss)
        );
        assert_eq!(
            gate.state(),
            RackGateState::Closed {
                reason: FallbackReason::DeadlineMiss,
                closed_block: 34,
            }
        );
        assert_eq!(
            gate.dispatch(FIRST, 35),
            GateOutcome::UseFallback(FallbackReason::DeadlineMiss)
        );
    }
}
