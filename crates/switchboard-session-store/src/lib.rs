//! SQLite persistence for provider operations and saved provider sessions.

mod account_profile_pin;
pub mod account_switch;
mod ephemeral_side_forks;
#[path = "side_sessions/ephemeral_side_sessions.rs"]
mod ephemeral_side_sessions;
#[path = "side_sessions/side_session_records.rs"]
pub mod side_session_records;
pub use provider_session_record::{PendingRestartTurn, StoredDelegateParent};
mod provider_operation_store;
mod provider_session_record;
mod provider_session_registration;
mod provider_store_error;
mod shared_session_store;
#[cfg(feature = "test-support")]
pub mod store_fixture;
#[cfg(any(test, feature = "test-support"))]
pub mod write_fixture;

pub use provider_operation_store::{
    PROVIDER_OPERATION_RETENTION_MONTHS, ProviderOperationStore,
    provider_operation_retention_cutoff_ms,
};
pub use provider_store_error::ProviderOperationStoreError;
pub use shared_session_store::SharedSessionStore;

/// Wakes readers when access changes independently of a database transaction.
#[derive(Clone, Debug)]
pub struct ReadScopeNotifier(std::sync::Arc<tokio::sync::watch::Sender<u64>>);

impl ReadScopeNotifier {
    pub fn notify(&self) {
        self.0.send_modify(|seq| *seq = seq.saturating_add(1));
    }
}
