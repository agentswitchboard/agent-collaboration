//! Mac side of the enrolled harness-account link.
mod discovery;
mod extension_sync;
mod onboarding;
mod reports;
mod service;
mod snapshot_publisher;
mod wire_mapping;

pub use service::{
    AccountEnrollment, AccountLink, Failure, ProfileSignIn, SignInPrompt, SignInResult,
    SignInSession, Started,
};
pub use switchboard_account_contracts::OnboardingMethod;
pub use switchboard_account_controller::PoolRequest;
pub use switchboard_credential_custody::skill_projection::WorkspaceResults;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

#[cfg(test)]
#[path = "ceremony_task_test.rs"]
mod ceremony_task_tests;
