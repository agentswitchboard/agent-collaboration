//! What every `codex-router session` command shares with its user: the help
//! text and the reasons a command stops. A leaf module, so the admit,
//! full-access and wait modules depend on it and never on each other's
//! callers.

use crate::host_command::operator_client::OperatorClientError;

pub(crate) const SESSION_ADMIT_HELP: &str = "\
codex-router session default-workspace show [--folder <path>] [--json]
codex-router session default-workspace set <workspace-id> [--folder <path>] [--json]
codex-router session default-workspace clear [--folder <path>] [--json]
codex-router session admit [--workspace <workspace-id>] [--session <session-id>]
                           [--harness antigravity|claude|codex|cursor]
                           [--approval-id <approval-id>] [--wait]
                           [--router-root <path>] [--json]
codex-router session request-full-access --workspace <workspace-id>
                           (--create <operation-id> | --elevate <central-session-id> --session <session-id>)
                           [--harness claude] [--note <text>] [--wait]
                           [--router-root <path>] [--json]

admit: admit a chat you opened directly (Antigravity, Claude Code, Codex or Cursor) so it
can use Central-backed collaboration (board, messages, wakes) and start delegate sessions.

When --workspace is omitted, a sole allowed workspace wins, then the nearest folder
default, then the Mac default. Use default-workspace show to list the choices.
A new chat needs this Mac's owner to approve it. The first admit asks Central for that
approval and prints its approval id and Switchboard link. The Host can finish the
admission automatically after approval. With --wait, the command stays for the owner's
decision and confirms admission. If admission still needs to finish, run the same admit
with --approval-id <approval-id> after approval. Admitting an admitted chat again keeps
its credential and token and needs no approval.

Without --session, the chat is found from SWITCHBOARD_SESSION_ID, or from exactly one of
ANTIGRAVITY_CONVERSATION_ID, CLAUDE_CODE_SESSION_ID, CODEX_THREAD_ID or
CURSOR_CONVERSATION_ID, which also names the harness.

request-full-access: ask this Mac's owner to allow one full-access start (--create, the
operation id the start will use) or one running Router session moving into full access
(--elevate, its Central session id and chat id). Prints the approval id and its Switchboard
link; --wait stays until the owner decides. Pass the approved id as fullAccessApprovalId on
that exact conversation_create or conversation_settings_set; Central uses it once.
";

pub(crate) const SWITCHBOARD_SESSION_VARIABLE: &str = "SWITCHBOARD_SESSION_ID";

#[derive(Debug, thiserror::Error)]
pub enum SessionCommandError {
    #[error(transparent)]
    Selection(#[from] codex_router_host::WorkspaceSelectionError),
    #[error(
        "The raise reply was lost for workspace {workspace} ({source_name}). Reconcile in Switchboard. Only for the same pending request, retry in this chat with codex-router session admit --workspace {workspace} --wait --json."
    )]
    RaiseUncertain {
        workspace: String,
        source_name: &'static str,
    },
    #[error("{0}\n\n{SESSION_ADMIT_HELP}")]
    Usage(String),
    #[error(
        "no session to admit: pass --session, or run inside a chat that sets {SWITCHBOARD_SESSION_VARIABLE} or one of ANTIGRAVITY_CONVERSATION_ID, CLAUDE_CODE_SESSION_ID, CODEX_THREAD_ID, CURSOR_CONVERSATION_ID"
    )]
    SessionMissing,
    #[error("several harness variables are set ({0}); pass --session and --harness")]
    SessionAmbiguous(String),
    #[error(
        "cannot tell which harness this chat runs in; pass --harness antigravity|claude|codex|cursor"
    )]
    HarnessMissing,
    #[error("unknown harness {0:?}: use antigravity, claude, codex or cursor")]
    HarnessUnknown(String),
    #[error(transparent)]
    Operator(#[from] OperatorClientError),
    #[error("session not admitted: {0}")]
    Refused(String),
    #[error("the Host reported success without the admitted session")]
    MissingAdmittedSession,
    #[error("the session approval could not be raised or read: {0}")]
    ApprovalCall(String),
    #[error("the Host reported success without the session approval")]
    MissingSessionApproval,
    #[error(
        "no active Switchboard Sign-in origin is available for this Mac. Run codex-router enrollment status"
    )]
    MissingApprovalOrigin,
    #[error("could not read machine enrollment metadata to build the approval link: {0}")]
    EnrollmentRead(String),
    #[error("{}", format_still_pending(approval_id, last_failure.as_deref()))]
    StillPending {
        approval_id: String,
        #[source]
        last_failure: Option<Box<SessionCommandError>>,
    },
    #[error("approval {approval_id} is {standing:?}, not approved; nothing was done with it")]
    NotApproved {
        approval_id: String,
        standing: codex_router_host::SessionApprovalStanding,
    },
    #[error("writing the admission result failed: {0}")]
    Output(#[source] std::io::Error),
}

fn format_still_pending(approval_id: &str, last_failure: Option<&SessionCommandError>) -> String {
    match last_failure {
        None => format!(
            "approval {approval_id} is still waiting for the Mac owner; run the command again to keep waiting"
        ),
        Some(cause) => format!(
            "approval {approval_id} could not be confirmed before stopping (last error: {cause}); check the Host and Central connection, then run the command again to keep waiting"
        ),
    }
}
