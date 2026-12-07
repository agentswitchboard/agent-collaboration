//! The session-log writer's public API against real SQLite files and their faults.
#![expect(
    clippy::expect_used,
    reason = "integration fixtures fail immediately when a store or a connection cannot be reached"
)]

mod v25_writer_faults;
