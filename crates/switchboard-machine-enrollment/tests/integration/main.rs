#![expect(
    clippy::expect_used,
    reason = "fixture setup and wire observations must fail at the test site"
)]

mod attempt_checkpoint;
mod captured_log;
mod captured_log_test;
mod device_login_journey;
mod enrollment_install_races;
mod scripted_sign_in;
mod secret_surfaces;

mod refresh_failure_log;
mod refresh_reply_identity;

mod response_boundaries;

mod pinned_sign_in_contract;

mod sign_in_tls_matrix;
