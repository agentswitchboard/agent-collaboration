//! `codex-router session admit`: admit a directly opened interactive chat on this Mac.
//!
//! The command resolves which chat to admit (from `--session`, `SWITCHBOARD_SESSION_ID` or
//! the one harness variable the chat exports) and asks the running Host over its operator
//! socket to register it with Central and give it a persistent Hop 1 token.

use std::{ffi::OsString, path::PathBuf, time::Duration};

use codex_router_host::{
    AdmittedSessionSummary, HostCoordinationPaths, OperatorFrame, OperatorRequest,
    TerminalClassification,
};

use crate::host_command::operator_client::{OperatorClientError, send_operator_request_streaming};

/// Two Central exchanges plus Keychain access, with room to spare.
const ADMIT_REQUEST_DEADLINE: Duration = Duration::from_secs(60);

pub(crate) const SESSION_ADMIT_HELP: &str = "\
codex-router session admit --workspace <workspace-id> [--session <session-id>]
                           [--harness antigravity|claude|codex|cursor]
                           [--router-root <path>] [--json]

Admit a chat you opened directly (Antigravity, Claude Code, Codex or Cursor) so it can use
Central-backed collaboration (board, messages, wakes) and start delegate sessions.

Without --session, the chat is found from SWITCHBOARD_SESSION_ID, or from exactly one of
ANTIGRAVITY_CONVERSATION_ID, CLAUDE_CODE_SESSION_ID, CODEX_THREAD_ID or
CURSOR_CONVERSATION_ID, which also names the harness. Admitting an admitted chat again
keeps its credential and token.
";

/// The environment variable each harness exports into its tool processes.
const HARNESS_VARIABLES: [(&str, &str); 4] = [
    ("ANTIGRAVITY_CONVERSATION_ID", "antigravity"),
    ("CLAUDE_CODE_SESSION_ID", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("CURSOR_CONVERSATION_ID", "cursor"),
];
const SWITCHBOARD_SESSION_VARIABLE: &str = "SWITCHBOARD_SESSION_ID";

/// `codex-router session ...`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SessionCommand {
    Admit(SessionAdmitArguments),
    Help,
}

/// The flags of `codex-router session admit`, before environment resolution.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SessionAdmitArguments {
    pub(crate) workspace_id: String,
    pub(crate) session_id: Option<String>,
    pub(crate) harness: Option<String>,
    pub(crate) router_root: Option<PathBuf>,
    pub(crate) json: bool,
}

/// The chat to admit, after flags and environment are combined.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedAdmission {
    pub(crate) session_id: String,
    pub(crate) harness: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionCommandError {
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
    #[error("writing the admission result failed: {0}")]
    Output(#[source] std::io::Error),
}

impl SessionCommand {
    pub(crate) fn parse(arguments: Vec<OsString>) -> Result<Self, SessionCommandError> {
        let mut arguments = arguments.into_iter().map(|argument| {
            argument.into_string().map_err(|_| {
                SessionCommandError::Usage("arguments must be valid Unicode".to_owned())
            })
        });
        match arguments.next().transpose()?.as_deref() {
            None | Some("--help" | "-h" | "help") => Ok(Self::Help),
            Some("admit") => {
                let mut parsed = SessionAdmitArguments::default();
                let mut workspace = None;
                while let Some(flag) = arguments.next().transpose()? {
                    let mut value = |name: &str| {
                        arguments.next().transpose()?.ok_or_else(|| {
                            SessionCommandError::Usage(format!("{name} needs a value"))
                        })
                    };
                    match flag.as_str() {
                        "--help" | "-h" => return Ok(Self::Help),
                        "--workspace" if workspace.is_none() => {
                            workspace = Some(value("--workspace")?);
                        }
                        "--session" if parsed.session_id.is_none() => {
                            parsed.session_id = Some(value("--session")?);
                        }
                        "--harness" if parsed.harness.is_none() => {
                            parsed.harness = Some(value("--harness")?);
                        }
                        "--router-root" if parsed.router_root.is_none() => {
                            parsed.router_root = Some(PathBuf::from(value("--router-root")?));
                        }
                        "--json" if !parsed.json => parsed.json = true,
                        other => {
                            return Err(SessionCommandError::Usage(format!(
                                "unexpected argument {other:?}"
                            )));
                        }
                    }
                }
                parsed.workspace_id = workspace.ok_or_else(|| {
                    SessionCommandError::Usage("--workspace is required".to_owned())
                })?;
                Ok(Self::Admit(parsed))
            }
            Some(other) => Err(SessionCommandError::Usage(format!(
                "unknown session command {other:?}"
            ))),
        }
    }
}

/// Combines the flags with the chat's environment into the exact session and harness.
pub(crate) fn resolve_admission<'env>(
    arguments: &SessionAdmitArguments,
    read_variable: impl Fn(&str) -> Option<&'env str>,
) -> Result<ResolvedAdmission, SessionCommandError> {
    let present = |name: &str| read_variable(name).filter(|value| !value.trim().is_empty());
    let harness_variables = HARNESS_VARIABLES
        .iter()
        .filter_map(|(variable, harness)| {
            present(variable).map(|value| (*variable, *harness, value))
        })
        .collect::<Vec<_>>();
    let single_harness = match harness_variables.as_slice() {
        [(_, harness, value)] => Some((*harness, *value)),
        _ => None,
    };
    let session_id = match (&arguments.session_id, present(SWITCHBOARD_SESSION_VARIABLE)) {
        (Some(session_id), _) => session_id.clone(),
        (None, Some(switchboard)) => switchboard.to_owned(),
        (None, None) => match harness_variables.as_slice() {
            [] => return Err(SessionCommandError::SessionMissing),
            [(_, _, value)] => (*value).to_owned(),
            several => {
                return Err(SessionCommandError::SessionAmbiguous(
                    several
                        .iter()
                        .map(|(variable, _, _)| *variable)
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            }
        },
    };
    let harness = match (&arguments.harness, single_harness) {
        (Some(harness), _) => harness.clone(),
        (None, Some((harness, _))) => harness.to_owned(),
        (None, None) => return Err(SessionCommandError::HarnessMissing),
    };
    if !HARNESS_VARIABLES.iter().any(|(_, known)| *known == harness) {
        return Err(SessionCommandError::HarnessUnknown(harness));
    }
    Ok(ResolvedAdmission {
        session_id,
        harness,
    })
}

/// Asks the running Host to admit the resolved chat and prints the result.
pub(crate) async fn run_session_admit<W: std::io::Write>(
    arguments: SessionAdmitArguments,
    context: &crate::CliContext,
    stdout: &mut W,
) -> Result<(), crate::CliError> {
    let resolved = resolve_admission(&arguments, |name| context.env_var(name))?;
    let router_root = crate::router_root_or_default(arguments.router_root.clone())?;
    let paths = HostCoordinationPaths::for_router_root(&router_root);
    let frames = send_operator_request_streaming(
        paths.operator_socket(),
        OperatorRequest::AdmitSession {
            session_id: resolved.session_id,
            workspace_id: arguments.workspace_id,
            harness: Some(resolved.harness),
        },
        ADMIT_REQUEST_DEADLINE,
        |_| {},
    )
    .await
    .map_err(SessionCommandError::from)?;
    let Some(OperatorFrame::Terminal(terminal)) = frames.last() else {
        return Err(SessionCommandError::Operator(OperatorClientError::MissingTerminal).into());
    };
    if terminal.classification() != TerminalClassification::Succeeded {
        return Err(SessionCommandError::Refused(terminal.message().to_owned()).into());
    }
    let admitted = terminal
        .admitted_session()
        .ok_or(SessionCommandError::MissingAdmittedSession)?;
    write_admission(stdout, admitted, arguments.json).map_err(SessionCommandError::Output)?;
    Ok(())
}

fn write_admission<W: std::io::Write>(
    stdout: &mut W,
    admitted: &AdmittedSessionSummary,
    json: bool,
) -> std::io::Result<()> {
    if json {
        serde_json::to_writer(&mut *stdout, admitted)?;
        return writeln!(stdout);
    }
    if admitted.already_admitted {
        writeln!(
            stdout,
            "Session {} was already admitted.",
            admitted.session_id
        )?;
    } else {
        writeln!(stdout, "Admitted session {}.", admitted.session_id)?;
    }
    writeln!(
        stdout,
        "  harness:            {} ({})",
        admitted.harness, admitted.endpoint_id
    )?;
    writeln!(stdout, "  workspace:          {}", admitted.workspace_id)?;
    writeln!(
        stdout,
        "  central session:    {}",
        admitted.central_session_id
    )?;
    if let Some(machine_id) = &admitted.machine_id {
        writeln!(stdout, "  machine:            {machine_id}")?;
    }
    match &admitted.dm_address {
        Some(address) => writeln!(
            stdout,
            "  dm address:         {}",
            serde_json::to_string(address).map_err(std::io::Error::other)?
        )?,
        None => writeln!(
            stdout,
            "  dm address:         unavailable (the running Host predates this field; run `agent-collaboration whoami` in the chat)"
        )?,
    }
    writeln!(
        stdout,
        "  token file (0600):  {}",
        admitted.token_file_path.display()
    )?;
    writeln!(
        stdout,
        "agent-collaboration in this chat now presents this token automatically."
    )
}

#[cfg(test)]
#[path = "session_command_test.rs"]
mod tests;
