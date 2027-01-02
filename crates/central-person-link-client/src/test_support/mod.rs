//! Loopback TLS and credentials for person-link integration tests.

#![expect(
    clippy::unwrap_used,
    reason = "fixture setup and required test receipts"
)]

mod approval_relay_fault;
pub mod faulty_item;
pub mod fixture_authority;
pub mod fixture_signin;
pub mod hung_successor_save;
pub mod login_secrets;
pub mod scripted_refusal;
