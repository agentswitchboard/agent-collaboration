//! Where the calling interactive session's persistent Hop 1 bearer token lives.
//!
//! `codex-router session admit` (the Host) writes one private token file per admitted
//! interactive session under `<router_root>/mcp-tokens/`. The `agent-collaboration` CLI
//! running inside that session reads the same file and presents it as
//! `Authorization: Bearer`. The name, format and safety checks belong to
//! [`interactive_session_token_file`], which both sides use.
//!
//! Managed sessions use an ephemeral token under `<service_directory>/mcp-tokens/`,
//! where the Host also keeps ACP stdio token files.

use std::path::Path;

pub use interactive_session_token_file::{
    InteractiveSessionTokenFiles, ManagedSessionTokenFiles, TokenFileError,
};
/// The wrapper a loaded token is held in; it clears the token's memory when dropped.
pub use zeroize::Zeroizing;

use crate::COLLABORATION_SERVICE_DIRECTORY_NAME;

/// The Router root that owns `service_directory`, when it is the standard
/// `<router_root>/agent-communication` layout.
#[must_use]
pub fn router_root_for_service_directory(service_directory: &Path) -> Option<&Path> {
    if service_directory.file_name()? == COLLABORATION_SERVICE_DIRECTORY_NAME {
        service_directory.parent()
    } else {
        None
    }
}

/// The persistent token files of the Router root that owns `service_directory`.
#[must_use]
pub fn token_files_for_service_directory(
    service_directory: &Path,
) -> Option<InteractiveSessionTokenFiles> {
    router_root_for_service_directory(service_directory).map(InteractiveSessionTokenFiles::new)
}

/// The ephemeral managed token files of this collaboration service directory.
#[must_use]
pub fn managed_token_files_for_service_directory(
    service_directory: &Path,
) -> ManagedSessionTokenFiles {
    ManagedSessionTokenFiles::new(service_directory)
}

#[cfg(test)]
#[path = "interactive_session_token_test.rs"]
mod tests;
