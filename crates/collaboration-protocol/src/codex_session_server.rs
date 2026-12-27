//! Which Codex server on this Mac has a session. A client that talks to Codex itself asks
//! this first, because a managed account's sessions are on a server of their own.
use crate::{CodexGeneration, SessionId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What the client needs the server for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CodexSessionServerPurpose {
    /// Watch the session. A stopped server stays stopped.
    Observe,
    /// Work in the session. A stopped server is started first, however long that takes.
    Open,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexSessionServerRequest {
    pub session_id: SessionId,
    pub purpose: CodexSessionServerPurpose,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CodexSessionServer {
    /// The server of the owner's own Codex, which the endpoint directory describes.
    Shared,
    /// The server of the managed account that the session belongs to.
    Account {
        codex_home: PathBuf,
        socket: PathBuf,
        /// Changes when the account's server is replaced.
        generation: CodexGeneration,
    },
    /// The account's server is stopped. Work on the session starts it.
    NotRunning,
    /// Somebody's work on the account is starting its server now.
    Starting,
    /// The account may not serve the session. The text says why.
    Refused { reason: String },
}
