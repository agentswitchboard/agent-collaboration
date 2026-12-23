//! SQLite persistence for provider operations and saved provider sessions.

mod account_profile_pin;
mod conversation_operation_projection;
mod provider_operation_record;
mod provider_operation_store;
mod provider_session_record;
mod provider_session_registration;
mod provider_store_error;

pub use conversation_operation_projection::conversation_operation_snapshot;
pub use provider_operation_record::ProviderOperationRecord;
pub use provider_operation_store::{
    PROVIDER_OPERATION_RETENTION_MONTHS, ProviderOperationAdmission,
    ProviderOperationAdmissionResult, ProviderOperationStore, StoredUncertainOperation,
    StoredUncertainOperationsScan, provider_operation_retention_cutoff_ms,
};
pub use provider_session_record::{
    ProviderRegistrationRead, ProviderSessionRecord, ProviderSessionResumeInputs,
    ReadableProviderRegistration, StoredDelegateParent,
};
pub use provider_session_registration::{
    ManagedEndpoint, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionEnding, RegistrationEnrollmentId, RegistrationOrganizationId, StoredEndCause,
    StoredHarness, StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};
pub use provider_store_error::ProviderOperationStoreError;

/// Wakes readers when access changes independently of a database transaction.
#[derive(Clone, Debug)]
pub struct ReadScopeNotifier(std::sync::Arc<tokio::sync::watch::Sender<u64>>);

impl ReadScopeNotifier {
    pub fn notify(&self) {
        self.0.send_modify(|seq| *seq = seq.saturating_add(1));
    }
}
