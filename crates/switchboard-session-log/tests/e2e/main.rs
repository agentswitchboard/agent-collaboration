//! Whole-process journeys of the session log: a writer child stopped outright and restarted.
#![expect(
    clippy::expect_used,
    reason = "journey fixtures fail immediately when the child or the store cannot be reached"
)]

mod crash_child;
mod v21_crash_atomicity;
mod v34_interval_saves;
mod v37_draft_journal;
