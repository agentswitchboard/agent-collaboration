#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
pub mod approval_harness;
pub mod client;
pub mod item_projection;
mod process;
pub mod protocol;
pub mod provider_binding;
pub mod sdk_discovery;
pub mod session_controls;
pub mod settings_catalog;
pub use approval_harness::{ClaudeSdkApprovalAttachment, ClaudeSdkApprovalHarness};
pub use client::ClaudeSdkClient;
pub use provider_binding::ClaudeSdkProvider;
pub use sdk_discovery::inspect_claude_sdk_installation;

use std::sync::{Mutex, MutexGuard};
fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
