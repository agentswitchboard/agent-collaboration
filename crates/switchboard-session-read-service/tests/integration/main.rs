//! The read service's public read port, driven directly over a real session log writer.
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "integration checks fail immediately on an unexpected reply or an unreadable store"
)]

mod concurrent_reads;
mod follow_join;
mod support;
mod v22_capture;
mod v22_cutoff_pins_and_restart;
mod v22_damaged_queue;
mod v22_feed_loss;
mod v22_guarded_hand_over;
mod v22_page_limits;
mod v22_pages_against_live_writer;
mod v22_pinned_queue;
mod v22_revocation;
mod v22_ticket_binding;
mod v23_live_text;
mod v24_search_reader;
mod v26_approval_reader;
mod v27_inspect_and_endings;
mod v27_load_admission;
mod v29_receipts_to_readers;
