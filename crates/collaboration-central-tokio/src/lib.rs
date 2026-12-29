//! Tokio capabilities for the runtime-independent central core.
#![forbid(unsafe_code)]

#[cfg(unix)]
mod kek_file;
#[cfg(unix)]
pub use kek_file::{KekFileError, load_kek_document_from_file};
mod kek_ledger;
pub use kek_ledger::{NativeFleetRegistry, enumerate_tokio_org_stores, open_tokio_org_store};
mod native_logging;
mod object_storage;
#[cfg(unix)]
mod organization_signin_link;
mod workspace_reply_due_work;
#[cfg(unix)]
pub use organization_signin_link::{OrganizationSignInLink, OrganizationSignInLinkError};
mod runtime_crypto;
#[cfg(feature = "test-support")]
pub use runtime_crypto::synthetic_expanded_ml_dsa_65_private_key;
pub use runtime_crypto::{
    NativeHmacSha512, NativeHmacSha512Key, NativeKek, NativeMlDsa65, NativeMlDsa65SigningKey,
    NativeSeedKeyWrap,
};
mod sign_in_crypto;
mod sign_in_trust;
#[cfg(feature = "test-support")]
pub use object_storage::ObjectStorage;
pub use object_storage::{StoreMigrations, direct_mail::NativeDirectMessageStore};
pub use sign_in_trust::NativeSignInTrust;
mod live_change_wakes;
mod workspace_host;
mod workspace_ticket_custody;
pub use workspace_host::{TokioWorkspaceHost, TokioWorkspaceStores};
#[cfg(feature = "test-support")]
mod fixture_machine_link;
#[cfg(feature = "test-support")]
pub use fixture_machine_link::FixtureMachineLink;
mod machine_call_queue;
mod machine_push_registry;
mod workspace_link;
pub use workspace_link::WorkspaceLink;
#[cfg(unix)]
mod workspace_server;
#[cfg(unix)]
pub use workspace_server::{TokioWorkspaceServer, TokioWorkspaceServerError};

#[cfg(all(unix, feature = "test-support"))]
pub mod test_support;
