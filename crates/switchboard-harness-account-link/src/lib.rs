//! Mac side of the enrolled harness-account link.
mod account_link;
mod ceremony_state;
mod discovery;
mod discovery_state;
mod extension_sync;
mod onboarding;
mod ports;
mod projection_state;
mod publisher_state;
mod reports;
mod service;
mod snapshot_publisher;
mod wire_mapping;

pub use account_link::AccountLink;
pub use ports::{
    AccountEnrollment, Failure, ProfileSignIn, SignInPrompt, SignInResult, SignInSession, Started,
};
pub use switchboard_account_contracts::OnboardingMethod;
pub use switchboard_account_controller::PoolRequest;
pub use switchboard_workspace_extensions::skill_projection::WorkspaceResults;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
#[path = "ceremony_task_test.rs"]
mod ceremony_task_tests;
