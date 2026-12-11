//! The command owner killed outright in a child process at each step of a command, then
//! reopened on the same log file (V29, V31, V39) with the durability its answers rest on (V36's
//! software half).
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "crash checks fail immediately on an unexpected answer or an unreadable store"
)]

#[path = "../support/mod.rs"]
mod support;

mod child_runs;
mod v29_command_kills;
mod v29_queue_and_repair_kills;
mod v29_save_internal_cuts;
mod v31_status_across_kills;
mod v36_durability_controls;
mod v39_rename_fork_kills;
