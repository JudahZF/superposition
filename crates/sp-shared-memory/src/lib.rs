#![deny(unsafe_code)]
//! The layout of one shared bank: header, block slots, and editor parameter feedback.
//!
//! The mappings live in `sp-shared-memory-os`. The one unsafe module here initializes the
//! large fixed layout directly on the heap to avoid stack overflow.

use std::fmt;
use std::mem::size_of;
use std::sync::atomic::Ordering;

mod bank_init;
mod parameter_feedback;
pub use parameter_feedback::{
    PARAMETER_FEEDBACK_CAPACITY_PER_SLOT, ParameterFeedbackBank, ParameterFeedbackError,
    ParameterFeedbackSnapshot, RestartCursor, RestartSnapshot,
};

pub use sp_protocol::{
    BLOCK_EVENT_PARAMETER, BLOCK_EVENT_SLOT_BYPASS, BLOCK_SLOT_COUNT, BlockEvent, BlockMetadata,
    BlockRequest, BlockSlot, BlockTicket, BlockTiming, CompletionSnapshot, MAX_CHANNELS,
    MAX_EVENTS, MAX_FRAMES, MAX_MIDI_EVENTS, MAX_PLUGINS_PER_RACK, MAX_RACKS, MidiEvent,
    PROTOCOL_MAGIC, PROTOCOL_VERSION, ProtocolError, ProtocolHeader, SlotState,
};

/// Number of stable banks of one rack.
pub const BANK_COUNT: usize = 2;

/// Callback-visible identity for one member of a stable dual-bank pair.
///
/// The bank index selects an allocation that never moves for the lifetime of its owner.
/// Its generation distinguishes a replacement worker from every previous worker that used
/// the same stable address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BankMetadata {
    /// Fixed index in the two-bank pair.
    pub index: usize,
    /// Nonzero worker generation stored in the bank header.
    pub generation: u64,
}

/// Complete fixed-layout contents of one independently usable shared bank.
///
/// This is the only structure intended to become an OS-mapped region. It
/// contains no Rust references, heap containers, strings, or Rust enum fields.
#[repr(C, align(64))]
pub struct SharedBank {
    /// Version and endpoint ownership control plane.
    pub header: ProtocolHeader,
    /// Fixed-capacity block data and state machine storage.
    pub slots: [BlockSlot; BLOCK_SLOT_COUNT],
    /// Worker-to-host latest native-editor parameter values, independent of audio slots.
    pub feedback: ParameterFeedbackBank,
}

impl SharedBank {
    /// Creates a compatible, zero-payload bank with the specified nonzero generation.
    ///
    /// # Errors
    ///
    /// Returns [`SharedMemoryError::Protocol`] when `generation` is zero, because a
    /// zero generation can never identify a request or a valid mapped bank.
    pub fn new(generation: u64) -> Result<Box<Self>, SharedMemoryError> {
        bank_init::new_boxed(generation)
    }

    /// Returns whether this bank's header and fixed layout match this build.
    #[must_use]
    pub fn is_compatible(&self) -> bool {
        self.header.is_compatible(bank_size_u32())
    }

    /// Returns the nonzero worker generation currently stored in this bank header.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.header.generation.load(Ordering::Acquire)
    }

    /// Returns whether every slot is free and no request can still be owned by a worker.
    ///
    /// An abandoned, requested, processing, or complete slot is deliberately not quiescent.
    /// A replacement must never overwrite or reuse any of those states while its worker may
    /// still map this bank.
    #[must_use]
    pub fn is_quiescent(&self) -> bool {
        self.slots
            .iter()
            .all(|slot| matches!(slot.metadata.state(), Ok(SlotState::Free)))
    }

    /// Validates mapped slot state and active request payloads without changing ownership.
    ///
    /// # Errors
    ///
    /// Returns a protocol error when a slot has an unknown state or malformed active request.
    pub fn validate_mapped_contents(&self) -> Result<(), ProtocolError> {
        self.slots
            .iter()
            .try_for_each(BlockSlot::validate_mapped_contents)
    }

    /// Allocates and publishes a request into the selected free slot. The host reads it
    /// `deadline_offset_ticks` after `published_tick`; zero keeps the one-block deadline.
    ///
    /// Input audio and bounded event payloads must be written into the selected slot
    /// before its request is published.
    ///
    /// # Errors
    ///
    /// Returns an error for an out-of-range slot, zero timestamp, or rejected protocol
    /// transition.
    pub fn request_timed_block_at(
        &mut self,
        slot_index: usize,
        request: BlockRequest,
        published_tick: u64,
        deadline_offset_ticks: u32,
    ) -> Result<BlockTicket, SharedMemoryError> {
        let slot = self
            .slots
            .get_mut(slot_index)
            .ok_or(SharedMemoryError::InvalidSlotIndex)?;
        if published_tick == 0 {
            return Err(ProtocolError::InvalidTimestamp.into());
        }
        let ticket = self.header.allocate_ticket()?;
        slot.publish_timed_request_at(ticket, request, published_tick, deadline_offset_ticks)?;
        Ok(ticket)
    }

    /// Returns one slot by its fixed index.
    #[must_use]
    pub fn slot(&self, slot_index: usize) -> Option<&BlockSlot> {
        self.slots.get(slot_index)
    }

    /// Returns one slot with exclusive mutable access.
    #[must_use]
    pub fn slot_mut(&mut self, slot_index: usize) -> Option<&mut BlockSlot> {
        self.slots.get_mut(slot_index)
    }
}

/// Errors returned by bank construction and request operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SharedMemoryError {
    /// The requested slot does not exist in the four-slot fixed bank.
    InvalidSlotIndex,
    /// A validated protocol state operation failed.
    Protocol(ProtocolError),
}

impl From<ProtocolError> for SharedMemoryError {
    fn from(error: ProtocolError) -> Self {
        Self::Protocol(error)
    }
}

impl fmt::Display for SharedMemoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSlotIndex => formatter.write_str("slot index is outside the fixed bank"),
            Self::Protocol(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SharedMemoryError {}

fn bank_size_u32() -> u32 {
    u32::try_from(size_of::<SharedBank>()).expect("bank layout exceeds u32 byte count")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    #[test]
    fn bank_layout_is_aligned_and_header_first() {
        assert_eq!(align_of::<SharedBank>(), 64);
        assert_eq!(size_of::<SharedBank>() % 64, 0);
        assert_eq!(offset_of!(SharedBank, header), 0);
        assert!(offset_of!(SharedBank, feedback) > offset_of!(SharedBank, slots));

        let bank = SharedBank::new(1).unwrap();
        assert!(bank.is_compatible());
        assert_eq!(bank.header.bank_bytes, bank_size_u32());
    }

    #[test]
    fn old_layout_version_is_rejected() {
        let mut bank = SharedBank::new(1).expect("bank");
        bank.header.version = PROTOCOL_VERSION - 1;
        assert!(!bank.is_compatible());
    }

    #[test]
    fn rejects_zero_generation() {
        assert!(matches!(
            SharedBank::new(0),
            Err(SharedMemoryError::Protocol(ProtocolError::InvalidTicket))
        ));
    }

    #[test]
    fn a_bank_initializes_on_two_megabyte_stack() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                assert!(SharedBank::new(11).expect("bank").is_compatible());
            })
            .expect("small-stack thread")
            .join()
            .expect("bank initialization");
    }

    #[test]
    fn request_uses_fixed_slot_and_protocol_ticket() {
        let mut bank = SharedBank::new(9).unwrap();
        let ticket = bank
            .request_timed_block_at(
                3,
                BlockRequest {
                    frame_count: 256,
                    input_channel_count: 2,
                    output_channel_count: 2,
                    midi_event_count: 256,
                    event_count: 256,
                    flags: 0,
                    sidechain_slots: 0,
                },
                1,
                0,
            )
            .unwrap();

        assert_eq!(ticket.generation, 9);
        assert_eq!(ticket.sequence, 1);
        assert_eq!(
            bank.slot(3).unwrap().metadata.state(),
            Ok(SlotState::Requested)
        );
        assert_eq!(
            bank.request_timed_block_at(4, BlockRequest::default(), 1, 0),
            Err(SharedMemoryError::InvalidSlotIndex)
        );
    }

    #[test]
    fn timed_request_preserves_its_publication_tick() {
        let mut bank = SharedBank::new(9).unwrap();
        let request = BlockRequest {
            frame_count: 256,
            input_channel_count: 2,
            output_channel_count: 2,
            midi_event_count: 256,
            event_count: 256,
            flags: 0,
            sidechain_slots: 0,
        };

        assert_eq!(
            bank.request_timed_block_at(1, request, 0, 0),
            Err(SharedMemoryError::Protocol(ProtocolError::InvalidTimestamp))
        );
        assert_eq!(bank.slot(1).unwrap().metadata.state(), Ok(SlotState::Free));

        let ticket = bank.request_timed_block_at(2, request, 123, 0).unwrap();
        let slot = bank.slot(2).unwrap();
        assert_eq!(ticket.generation, 9);
        assert_eq!(ticket.sequence, 1);
        assert_eq!(slot.metadata.state(), Ok(SlotState::Requested));
        assert_eq!(
            slot.metadata.request_published_tick.load(Ordering::Acquire),
            123
        );
    }
}
