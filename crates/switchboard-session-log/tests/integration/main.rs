//! The session log's public store, read and written through its own API.
#![expect(
    clippy::expect_used,
    reason = "integration fixtures fail immediately on an invalid specimen or an unreadable store"
)]

#[path = "../support/session_log_fixtures.rs"]
mod session_log_fixtures;
mod v24_search_index;
mod v28_event_formats;
mod v29_receipt_index;
