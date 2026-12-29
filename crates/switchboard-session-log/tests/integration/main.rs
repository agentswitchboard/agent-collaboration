//! The session log's public store, read and written through its own API.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration fixtures fail immediately on an invalid specimen, an unexpected outcome or an unreadable store"
)]

#[path = "../support/session_log_fixtures.rs"]
mod session_log_fixtures;
mod stored_values_of_another_type;
mod upgrade_0_1_256;
mod v24_search_index;
mod v28_event_formats;
mod v29_receipt_index;
mod v29_waiting_bytes_and_kept_bodies;
