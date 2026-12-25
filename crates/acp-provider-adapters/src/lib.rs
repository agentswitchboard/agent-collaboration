//! Concrete provider interpretation, kept outside the shared ACP runtime.

// The owning-check registry names this crate by its external name, so the one source file also
// compiles inside this package's integration tests (`#[path]`), where that name is the dependency.
#[cfg(feature = "test-support")]
extern crate self as acp_provider_adapters;

mod antigravity_behavior;
pub mod antigravity_profile_adapter;
pub mod antigravity_steps;
mod claude_behavior;
mod claude_launch;
mod cursor_behavior;
mod cursor_question_extension;
mod custom_behavior;
mod model_reasoning_metadata;
mod selected_skill_content;
pub use custom_behavior::{CustomAcpBehavior, CustomAcpExtras};
mod standard_behavior;

pub use antigravity_behavior::AntigravityAcpBehavior;
pub use claude_behavior::{ClaudeAcpBehavior, ClaudeSkillSource};
pub use claude_launch::{
    CLAUDE_ACP_PACKAGE_NAME, ClaudeLaunchIdentity, ClaudeLaunchUnavailable, PreparedClaudeLaunch,
    QUALIFIED_CLAUDE_ACP_VERSION, QUALIFIED_CLAUDE_SDK_VERSION, inspect_claude_acp_package_version,
    prepare_claude_launch,
};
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

pub const CURSOR_PERSISTENCE_DISCLOSURE: &str =
    "Cursor allowlist (Cursor decides whether global or per-project)";
pub const CLAUDE_PERSISTENCE_DISCLOSURE: &str = "May add a Claude Code permission rule to its local settings, or apply only to this Session; Claude chooses and does not report which.";
