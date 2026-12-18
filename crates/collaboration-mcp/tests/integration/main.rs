//! collaboration-mcp's public `/mcp/session` command tools on a real loopback listener, built
//! only from the package's public API, over a real ticket authority feed, real ML-DSA-65
//! tickets, real local owner proofs, a real session log and the Router's real command owner.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "integration checks fail immediately on an unexpected reply or an unreadable store"
)]
#![expect(
    clippy::indexing_slicing,
    reason = "replies are read by indexing serde_json values; a missing key reads as null and fails the assertion that names it"
)]

#[path = "../support/command_owner_fixture.rs"]
mod command_owner_fixture;
#[path = "../support/read_ticket_fixture.rs"]
mod read_ticket_fixture;

mod command_requests;
mod mcp_preload_http;
mod session_command_rig;

mod session_command_drive_and_release;
mod session_command_http;
