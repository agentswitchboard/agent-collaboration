//! Test-only recorders and native permission answers for ACP integration fixtures.
pub mod conversation_operation_recorder;
pub mod native_approval_peer;
pub mod native_permission_echo;
pub mod recording_scratch_scopes;

#[cfg(feature = "test-support")]
pub mod binding_preservation;
