#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::expect_used,
    reason = "integration test fixtures fail immediately on invalid test specimens or poisoned locks"
)]

mod admission_and_ready_test;
mod authority_and_runs_test;
mod endings_and_stops_test;
mod harness;
mod wait_log_gate_test;
