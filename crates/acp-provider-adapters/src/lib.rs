//! Concrete provider interpretation, kept outside the shared ACP runtime.

mod antigravity_behavior;
pub mod antigravity_profile_adapter;
pub mod antigravity_steps;
mod cursor_behavior;
mod model_reasoning_metadata;
mod offered_commands;
mod selected_skill_content;
mod standard_behavior;

pub use antigravity_behavior::AntigravityAcpBehavior;
pub use cursor_behavior::CursorAcpBehavior;
pub use standard_behavior::StandardAcpBehavior;

/// The owning checks of Router-owned contracts, shared by every part test and the live recording
/// checker (`examples/check_recording.rs`). Never built for production.
#[cfg(feature = "test-support")]
pub mod owned_contract_checks;

#[cfg(feature = "test-support")]
pub const ANTIGRAVITY_FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/support/antigravity_fixture.ts"
);
