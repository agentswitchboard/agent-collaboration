//! Dedicated private (`0600`) SQLite store for Mac Router machine identity,
//! enrollment credentials, and universal encrypted session credentials.

mod credentials_store;
mod enrollment_metadata_read;
mod enrollment_row;
mod enrollment_row_store;
mod legacy_migration;
mod machine_identity_store;
mod private_file_guard;
mod rex_pane_binding;
mod rex_pane_binding_store;
mod session_credential;
mod session_credential_store;
mod upgrade_rescue;

pub use credentials_store::{CREDENTIALS_DATABASE, CredentialsStore, CredentialsStoreError};
pub use enrollment_metadata_read::{
    EnrollmentMetadataQueryError, EnrollmentMetadataReadError, MachineEnrollmentMetadataRow,
    read_machine_enrollment_row, read_machine_enrollment_row_in_directory,
};
pub use enrollment_row::{
    EnrollmentRowCorruption, StoredEnrollmentEnd, StoredEnrollmentRow, StoredEnrollmentRowMetadata,
    StoredInvalidEnrollmentReason,
};
pub use enrollment_row_store::{EnrollmentRowChange, EnrollmentRowStoreError, EnrollmentRowWrite};
pub use machine_identity_store::{
    MachineIdentityError, load_or_create_machine_id, load_or_create_machine_id_with_clock,
};
pub use rex_pane_binding::{StoredRexPane, StoredRexPanes};
pub use session_credential::{
    SessionCredentialStoreError, SessionCredentialWrite, StoredCredentialHarness,
    StoredCredentialState, StoredSessionCredential,
};
pub use upgrade_rescue::{
    rescue_legacy_machine_identity_from_path, rescue_legacy_provider_secrets_from_path,
};
