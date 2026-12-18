//! Presents the calling session's Hop 1 bearer token on its collaboration API calls.
//!
//! `codex-router session admit` writes an admitted interactive session's token under
//! `<router_root>/mcp-tokens/`. A command run inside that session finds its own file from
//! the session identity its harness exports (or `SWITCHBOARD_SESSION_ID`) and sends the
//! token as `Authorization: Bearer`, so an already-open chat authenticates without any
//! setup. A managed session finds its active generation's token under the collaboration
//! service directory. A session with no token calls unproven. An unsafe token file
//! or directory fails the command locally.
use crate::current_session_identity::resolve_caller_session_identity;
use collaboration_client::{
    ClientError, CollaborationAccess, CollaborationClient, ConversationClient,
    ConversationClientError,
    interactive_session_token::{
        TokenFileError, Zeroizing, managed_token_files_for_service_directory,
        token_files_for_service_directory,
    },
    protocol::EndpointRef,
};
use std::{ffi::OsString, io, path::Path};

/// The client name every caller-bearing command connects under.
const CLIENT_NAME: &str = "agent-collaboration";
/// The discovery stage a refused token file reports through `ClientError::Discovery`.
const CALLER_TOKEN_STAGE: &str = "caller-session-token";

/// The caller session's token file exists but cannot be used. The token is never included.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CallerTokenError {
    #[error("{0}. {next_step}", next_step = .0.next_step())]
    Persistent(#[source] TokenFileError),
    #[error("{0}. Check the reported path and restore the managed session to issue a fresh token")]
    Managed(#[source] TokenFileError),
}

/// A per-session shell's own Hop 1 bearer token, provisioned outside the Router
/// (`approvals/DEL-15`). When set it is presented as is; the Router checks it.
const MCP_BEARER_TOKEN_VARIABLE: &str = "SWITCHBOARD_MCP_BEARER_TOKEN";

/// The calling session's bearer token: the shell's `SWITCHBOARD_MCP_BEARER_TOKEN` when set,
/// then the managed session file, then the persistent interactive file.
///
/// `Ok(None)` when there is no explicit bearer and no token file for a resolved caller.
pub(crate) fn caller_bearer_token(
    service_directory: &Path,
    read_variable: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<Zeroizing<String>>, CallerTokenError> {
    if let Some(token) = read_variable(MCP_BEARER_TOKEN_VARIABLE)
        .and_then(|value| value.into_string().ok())
        .filter(|token| !token.is_empty())
    {
        return Ok(Some(Zeroizing::new(token)));
    }
    let Ok(caller) = resolve_caller_session_identity(read_variable) else {
        return Ok(None);
    };
    if let Some(token) = managed_token_files_for_service_directory(service_directory)
        .read(&caller.session_id)
        .map_err(CallerTokenError::Managed)?
    {
        return Ok(Some(token));
    }
    let Some(files) = token_files_for_service_directory(service_directory) else {
        return Ok(None);
    };
    files
        .read(&caller.session_id)
        .map_err(CallerTokenError::Persistent)
}

/// Connects to the collaboration API in `directory` as the calling session.
///
/// A refused token file is written to standard error with its path, because several
/// commands fold every connect failure into one typed refusal, then answered as a
/// `ClientError::Discovery` so each command's own failure report still runs.
pub(crate) async fn connect_as_caller(
    directory: &Path,
) -> Result<CollaborationClient, ClientError> {
    connect_with_caller_token(directory, read_process_variable).await
}

/// Carrier access to the collaboration API in `directory`, presenting the calling
/// session's token on its API calls. Failures report as in [`connect_as_caller`].
pub(crate) fn caller_access(directory: &Path) -> Result<CollaborationAccess, ClientError> {
    Ok(
        match caller_token_or_report(directory, read_process_variable)? {
            Some(token) => CollaborationAccess::api_with_bearer_token(directory, token),
            None => CollaborationAccess::api(directory),
        },
    )
}

/// Connects a conversation client to `endpoint` through [`caller_access`].
pub(crate) async fn connect_conversation_as_caller(
    directory: &Path,
    endpoint: &EndpointRef,
) -> Result<ConversationClient, ConversationClientError> {
    ConversationClient::connect(&caller_access(directory)?, endpoint).await
}

async fn connect_with_caller_token(
    directory: &Path,
    read_variable: impl Fn(&str) -> Option<OsString>,
) -> Result<CollaborationClient, ClientError> {
    let token = caller_token_or_report(directory, read_variable)?;
    let client =
        CollaborationClient::connect(directory, CLIENT_NAME, env!("CARGO_PKG_VERSION")).await?;
    Ok(match token {
        Some(token) => client.with_bearer_token(token),
        None => client,
    })
}

fn caller_token_or_report(
    directory: &Path,
    read_variable: impl Fn(&str) -> Option<OsString>,
) -> Result<Option<Zeroizing<String>>, ClientError> {
    caller_bearer_token(directory, read_variable).map_err(|error| {
        let message = error.to_string();
        eprintln!("agent-collaboration: {message}");
        ClientError::Discovery {
            stage: CALLER_TOKEN_STAGE,
            source: io::Error::new(io::ErrorKind::InvalidData, message),
        }
    })
}

fn read_process_variable(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

#[cfg(test)]
#[path = "caller_token_test.rs"]
mod tests;
