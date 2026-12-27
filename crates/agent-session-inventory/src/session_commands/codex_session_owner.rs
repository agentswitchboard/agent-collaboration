//! Whose a Codex session is, when only its id is known. A session of a managed account is
//! never taken for the person's own because something could not be read.
use super::{
    ManagedSessionFolders, SessionsCommandError, managed_codex_sessions::ask_to_open,
    read_managed_session_folders,
};
use crate::picker_runtime_status::ManagedSessionCoverage;
use codex_native_integration::folder_holds_thread;
use collaboration_client::protocol::CodexSessionServer;
use futures_util::future::join_all;
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CodexSessionOwner {
    /// It is on the shared server.
    Person,
    /// It is on the server of the managed account with this label.
    Account(String),
}

fn unknown(reason: impl Into<String>) -> SessionsCommandError {
    SessionsCommandError::SessionOwnerUnknown {
        reason: reason.into(),
    }
}

/// The person's own folder decides first, as in the Router's rule. Then the Router's answer
/// counts, and without one what the accounts' folders say, if all of them could be read.
///
/// `service_directory` is absent in the local mode, which knows no accounts. With
/// `starts_nothing` the Router is not asked, because its answer starts the account's server.
pub async fn find_codex_session_owner(
    service_directory: Option<&Path>,
    codex_home: &Path,
    session_id: &str,
    starts_nothing: bool,
) -> Result<CodexSessionOwner, SessionsCommandError> {
    let Some(service_directory) = service_directory else {
        return Ok(CodexSessionOwner::Person);
    };
    // A catalogue that cannot be read settles nothing, and the search goes on.
    if folder_holds_thread(codex_home, session_id).await == Ok(true) {
        return Ok(CodexSessionOwner::Person);
    }
    let folders = read_managed_session_folders(Some(service_directory)).await;
    match folders.coverage {
        // This Router has no managed accounts: every session is on the shared server.
        ManagedSessionCoverage::NotAsked | ManagedSessionCoverage::OlderRouter => {
            return Ok(CodexSessionOwner::Person);
        }
        ManagedSessionCoverage::Missing | ManagedSessionCoverage::Incomplete => {
            return Err(unknown(
                "the Router does not run, or could not name its Codex accounts",
            ));
        }
        ManagedSessionCoverage::Complete if folders.accounts.is_empty() => {
            return Ok(CodexSessionOwner::Person);
        }
        ManagedSessionCoverage::Complete => {}
    }
    let in_folders = account_with_thread(&folders, session_id).await;
    if starts_nothing {
        return in_folders.map_err(unknown);
    }
    // It is opened on that account's server next, and the Router decides then.
    if let Ok(account @ CodexSessionOwner::Account(_)) = in_folders {
        return Ok(account);
    }
    match ask_to_open(service_directory, session_id.to_owned()).await? {
        Ok(CodexSessionServer::Shared) => Ok(CodexSessionOwner::Person),
        Ok(CodexSessionServer::Account { codex_home, .. }) => Ok(CodexSessionOwner::Account(
            folders.label_of(&codex_home).to_owned(),
        )),
        Ok(CodexSessionServer::Refused { reason }) => {
            Err(SessionsCommandError::ManagedSessionRefused { reason })
        }
        Ok(CodexSessionServer::NotRunning | CodexSessionServer::Starting) => Err(unknown(
            "its account's Codex server ended meanwhile; try again",
        )),
        Err(error) => in_folders.map_err(|unread| {
            unknown(format!("the Router did not answer ({error}), and {unread}"))
        }),
    }
}

/// The error names the first account whose folder could not be read.
async fn account_with_thread(
    folders: &ManagedSessionFolders,
    session_id: &str,
) -> Result<CodexSessionOwner, String> {
    let reads = folders
        .accounts
        .iter()
        .map(|account| folder_holds_thread(&account.codex_home, session_id));
    let mut unread = None;
    for (account, holds) in folders.accounts.iter().zip(join_all(reads).await) {
        match holds {
            Ok(true) => return Ok(CodexSessionOwner::Account(account.label.clone())),
            Ok(false) => {}
            Err(_) => unread = unread.or(Some(&account.label)),
        }
    }
    unread.map_or(Ok(CodexSessionOwner::Person), |label| {
        Err(format!(
            "the sessions of the Codex account \"{label}\" could not be read"
        ))
    })
}

#[cfg(test)]
#[path = "codex_session_owner_test.rs"]
mod tests;
