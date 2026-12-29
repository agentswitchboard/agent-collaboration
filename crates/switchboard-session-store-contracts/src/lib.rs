//! Provider session records and exclusive write and read-only access contracts.
#![forbid(unsafe_code)]

mod conversation_operation_projection;
mod provider_operation_record;
mod provider_session_record;
mod provider_session_registration;
mod session_command_gate;
mod session_store;
mod session_store_error;

pub use conversation_operation_projection::conversation_operation_snapshot;
pub use provider_operation_record::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderOperationRecord,
    StoredUncertainOperation, decode_pin, valid_pin,
};
pub use provider_session_record::{
    ProviderSessionRecord, ProviderSessionResumeInputs, ProviderTurnHistory,
    RecordedAccountProfileId, SavedSessionPath,
};
pub use provider_session_registration::{
    ManagedEndpoint, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationRead, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding, ReadableProviderRegistration,
    RegistrationEnrollmentId, RegistrationOrganizationId, StoredEndCause, StoredHarness,
    StoredSessionKind, StoredSessionSettlement, StoredSessionTime,
};
pub use session_command_gate::{SavedSessionCommand, SessionCommandRefusal, SessionDesiredState};
pub use session_store::{
    ArchivedSession, SessionStore, SessionStoreGuard, SessionStoreReadPort, StoreFuture,
};
pub use session_store_error::SessionStoreError;
