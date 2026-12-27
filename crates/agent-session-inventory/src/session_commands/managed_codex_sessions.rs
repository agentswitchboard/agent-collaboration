//! Sessions of the managed Codex accounts of this Mac: where they are stored, and how the
//! terminal opens one on its account's own server.
use super::{SessionActionSelection, SessionsCommandError, SessionsLaunchTarget};
use crate::picker_runtime_status::ManagedSessionCoverage;
use codex_native_integration::{SessionLaunch, asks_for_other_thread_settings};
use collaboration_client::{
    ClientError, CollaborationClient,
    protocol::{CodexAccountFolder, CodexSessionServer, SessionId},
};
use std::{ffi::OsString, path::Path, path::PathBuf, process::Command, time::Duration};

/// How long a list waits for the Router. Without its answer it shows the owner's own sessions.
const FOLDERS_LIMIT: Duration = Duration::from_secs(5);

/// What the person reads for an account without a label.
const UNNAMED_ACCOUNT: &str = "unnamed account";

/// The accounts' folders, and what a list has to say about them.
#[derive(Clone, Debug, Default)]
pub struct ManagedSessionFolders {
    pub accounts: Vec<CodexAccountFolder>,
    pub coverage: ManagedSessionCoverage,
}

impl ManagedSessionFolders {
    /// The label of the account that keeps its sessions in this folder.
    pub fn label_of(&self, codex_home: &Path) -> &str {
        self.accounts
            .iter()
            .find(|account| account.codex_home == codex_home)
            .map_or(UNNAMED_ACCOUNT, |account| &account.label)
    }
}

/// Ask the Router for the folders. Without a service directory this is the local mode, which
/// uses no Router and has nothing to say about it.
pub async fn read_managed_session_folders(
    service_directory: Option<&Path>,
) -> ManagedSessionFolders {
    let Some(directory) = service_directory else {
        return ManagedSessionFolders::default();
    };
    let ask = async {
        let client = CollaborationClient::connect(
            directory,
            "agent-sessions-accounts",
            env!("CARGO_PKG_VERSION"),
        )
        .await?;
        client.codex_account_folders().await
    };
    match tokio::time::timeout(FOLDERS_LIMIT, ask).await {
        Ok(Ok(Some(mut folders))) if !folders.unavailable => {
            for account in &mut folders.accounts {
                if account.label.trim().is_empty() {
                    UNNAMED_ACCOUNT.clone_into(&mut account.label);
                }
            }
            ManagedSessionFolders {
                accounts: folders.accounts,
                coverage: ManagedSessionCoverage::Complete,
            }
        }
        Ok(Ok(None)) => ManagedSessionFolders {
            accounts: Vec::new(),
            coverage: ManagedSessionCoverage::OlderRouter,
        },
        // Not running, or without its account store.
        Ok(Ok(Some(_)) | Err(_)) | Err(_) => ManagedSessionFolders {
            accounts: Vec::new(),
            coverage: ManagedSessionCoverage::Missing,
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedSessionAction {
    Resume,
    Fork,
}

/// What the person reads before Codex starts, if anything.
fn notice_before_start(
    action: ManagedSessionAction,
    codex_args: &[OsString],
) -> Option<&'static str> {
    match action {
        ManagedSessionAction::Fork => Some(
            "agent-sessions: this fork stays on the same Codex account; it has no Router tools, and the Router does not know it until you admit it (`codex-router session admit`)",
        ),
        ManagedSessionAction::Resume if asks_for_other_thread_settings(codex_args) => Some(
            "agent-sessions: your arguments change this session's settings, so Codex reloads it without the Router's tools until the Router next loads it",
        ),
        ManagedSessionAction::Resume => None,
    }
}

/// Open the session on its account's server. The Router starts that server when it does not
/// run, and loads the session there with the Router's tools.
pub(super) fn run_managed_codex(
    launch_target: &SessionsLaunchTarget,
    codex_args: &[OsString],
    selection: &SessionActionSelection,
    action: ManagedSessionAction,
) -> Result<(), SessionsCommandError> {
    let SessionsLaunchTarget::Hosted {
        service_directory, ..
    } = launch_target
    else {
        return Err(SessionsCommandError::ManagedSessionNeedsRouter);
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(SessionsCommandError::Runtime)?;
    let (codex_home, socket) =
        runtime.block_on(account_server(service_directory, selection.session_id()))?;
    drop(runtime);
    if let Some(notice) = notice_before_start(action, codex_args) {
        eprintln!("{notice}");
    }
    let session = selection.session_id();
    let launch = match action {
        ManagedSessionAction::Resume => {
            SessionLaunch::resume_on_account(&socket, codex_args, &session)
        }
        ManagedSessionAction::Fork => {
            SessionLaunch::fork_on_account(&socket, codex_args, &session, &selection.model_choice)
        }
    };
    let status = Command::new("codex")
        .args(launch.arguments())
        .env("CODEX_HOME", codex_home)
        .status()
        .map_err(SessionsCommandError::CodexLaunch)?;
    if status.success() {
        Ok(())
    } else {
        Err(SessionsCommandError::CodexExit {
            status: status.to_string(),
        })
    }
}

/// The Router's answer to who has this session, for work on it. It starts the server of a
/// managed account and loads the session there. The inner error is a Router without an answer.
pub(super) async fn ask_to_open(
    service_directory: &Path,
    session: String,
) -> Result<Result<CodexSessionServer, ClientError>, SessionsCommandError> {
    let session =
        SessionId::try_from(session).map_err(|_| SessionsCommandError::UnsafeSessionId)?;
    let ask = async {
        let client = CollaborationClient::connect(
            service_directory,
            "agent-sessions-open",
            env!("CARGO_PKG_VERSION"),
        )
        .await?;
        client.open_codex_session_server(session).await
    };
    // A server can need long to start (D204). The person sees that it does.
    Ok(collaboration_client::with_server_wait_reporter(
        |line| eprintln!("agent-sessions: {line}"),
        ask,
    )
    .await)
}

async fn account_server(
    service_directory: &Path,
    session: String,
) -> Result<(PathBuf, PathBuf), SessionsCommandError> {
    let refused = |reason: String| SessionsCommandError::ManagedSessionRefused { reason };
    let answer = ask_to_open(service_directory, session).await?;
    match answer.map_err(|error| refused(error.to_string()))? {
        CodexSessionServer::Account {
            codex_home, socket, ..
        } => Ok((codex_home, socket)),
        CodexSessionServer::Refused { reason } => Err(refused(reason)),
        CodexSessionServer::NotRunning | CodexSessionServer::Starting => Err(refused(
            "its account's Codex server ended meanwhile; try again".to_owned(),
        )),
        CodexSessionServer::Shared => Err(refused(
            "the Router does not have it on a managed account any more; reload the list".to_owned(),
        )),
    }
}

#[cfg(test)]
#[path = "managed_codex_sessions_tests.rs"]
mod tests;
