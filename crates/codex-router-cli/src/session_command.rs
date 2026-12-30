//! `codex-router session admit`: admit a directly opened interactive chat on this Mac.
//!
//! The command resolves which chat to admit (from `--session`, `SWITCHBOARD_SESSION_ID` or
//! the one harness variable the chat exports) and asks the running Host over its operator
//! socket to register it with Central and give it a persistent Hop 1 token.

#[path = "session_workspace_command.rs"]
mod workspace;
use codex_router_host::{AdmissionSelection, WorkspaceAction, WorkspaceReply, WorkspaceSource};
use collaboration_client::RexPaneOfChat;
use std::{ffi::OsString, path::PathBuf, time::Duration};

use codex_router_host::{
    AdmittedSessionSummary, HostCoordinationPaths, OperatorFrame, OperatorRequest,
    PendingSessionAdmissionSummary, TerminalClassification,
};

use crate::host_command::operator_client::{
    OperatorClientError, request_operator_terminal, send_operator_request_streaming,
};
use crate::session_approval_wait::{approval_link, resolve_approval_origin};
use crate::session_command_contract::SWITCHBOARD_SESSION_VARIABLE;
pub(crate) use crate::session_command_contract::{SESSION_ADMIT_HELP, SessionCommandError};

/// Two Central exchanges plus Keychain access, with room to spare.
const ADMIT_REQUEST_DEADLINE: Duration = Duration::from_secs(60);

/// The environment variable each harness exports into its tool processes.
const HARNESS_VARIABLES: [(&str, &str); 4] = [
    ("ANTIGRAVITY_CONVERSATION_ID", "antigravity"),
    ("CLAUDE_CODE_SESSION_ID", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("CURSOR_CONVERSATION_ID", "cursor"),
];

/// `codex-router session ...`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SessionCommand {
    Admit(SessionAdmitArguments),
    Defaults(workspace::DefaultWorkspaceCommand),
    RequestFullAccess(crate::session_full_access_command::FullAccessRequestArguments),
    Help,
}

/// The flags of `codex-router session admit`, before environment resolution.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SessionAdmitArguments {
    pub(crate) workspace_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) harness: Option<String>,
    pub(crate) approval_id: Option<String>,
    /// Stay until the owner decides, then finish the admission.
    pub(crate) wait: bool,
    pub(crate) router_root: Option<PathBuf>,
    pub(crate) json: bool,
}

/// The chat to admit, after flags and environment are combined.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedAdmission {
    pub(crate) session_id: String,
    pub(crate) harness: String,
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
            Some("default-workspace") => {
                workspace::DefaultWorkspaceCommand::parse(arguments.collect::<Result<Vec<_>, _>>()?)
                    .map(Self::Defaults)
            }
            Some("admit") => {
                let mut parsed = SessionAdmitArguments::default();
                let mut workspace = None;
                while let Some(flag) = arguments.next().transpose()? {
                    let mut value = |name: &str| {
                        arguments
                            .next()
                            .transpose()?
                            .filter(|v| !v.trim().is_empty() && !v.starts_with("--"))
                            .ok_or_else(|| {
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
                        "--approval-id" if parsed.approval_id.is_none() => {
                            parsed.approval_id = Some(value("--approval-id")?);
                        }
                        "--wait" if !parsed.wait => {
                            parsed.wait = true;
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
                parsed.workspace_id = workspace;
                Ok(Self::Admit(parsed))
            }
            Some("request-full-access") => {
                let rest = arguments.collect::<Result<Vec<_>, _>>()?;
                Ok(
                    crate::session_full_access_command::FullAccessRequestArguments::parse(rest)?
                        .map_or(Self::Help, Self::RequestFullAccess),
                )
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

/// The pane to bind, when the admitted chat is the one that runs this command in Rex.
fn rex_binding_request(
    arguments: &SessionAdmitArguments,
    resolved: &ResolvedAdmission,
    context: &crate::CliContext,
) -> Option<OperatorRequest> {
    let pane = RexPaneOfChat::from_environment(|name| context.env_var(name).map(OsString::from))?;
    (arguments
        .session_id
        .as_ref()
        .is_none_or(|id| id == &pane.session_id)
        && pane.session_id == resolved.session_id
        && pane.harness == resolved.harness)
        .then_some(OperatorRequest::BindRexSurface {
            session_id: pane.session_id,
            harness: pane.harness.to_owned(),
            rex_server: pane.rex_server,
            rex_block: pane.rex_block,
        })
}

/// Whether the chat's Rex pane is bound, and if not, why.
#[derive(Clone, Debug, Eq, PartialEq)]
enum RexBinding {
    Bound,
    NotBound { reason: String },
}

/// Nothing for a chat outside Rex. Whatever the answer, the admission itself stands.
async fn bind_after_admission(
    socket: &std::path::Path,
    request: Option<OperatorRequest>,
    clock: &dyn router_clock::RuntimeClock,
) -> Option<RexBinding> {
    let request = request?;
    let answer =
        request_operator_terminal(socket, request.clone(), clock, ADMIT_REQUEST_DEADLINE).await;
    let reason = match answer {
        Ok(reply) if reply.request() != &request => "the Router answered another request".into(),
        Ok(reply) if reply.classification() == TerminalClassification::Succeeded => {
            return Some(RexBinding::Bound);
        }
        Ok(reply) => reply.message().to_owned(),
        Err(error) => error.to_string(),
    };
    Some(RexBinding::NotBound { reason })
}

/// Runs one `codex-router session` command. The clock made here is the one
/// clock `--wait` reads between approval checks.
pub(crate) async fn run_session_command<W: std::io::Write>(
    command: SessionCommand,
    context: &crate::CliContext,
    stdout: &mut W,
) -> Result<(), crate::CliError> {
    let clock = router_clock::SystemRuntimeClock::new();
    match command {
        SessionCommand::Defaults(command) => {
            let router_root = command.router_root.clone();
            let done = command.run(stdout).await;
            announce_rex_pane(router_root, context, &clock).await;
            done
        }
        SessionCommand::Admit(arguments) => {
            run_session_admit(arguments, context, &clock, stdout).await
        }
        SessionCommand::RequestFullAccess(arguments) => {
            let router_root = arguments.router_root.clone();
            let done = crate::session_full_access_command::run_request_full_access(
                arguments, &clock, stdout,
            )
            .await;
            announce_rex_pane(router_root, context, &clock).await;
            done
        }
        SessionCommand::Help => {
            write!(stdout, "{SESSION_ADMIT_HELP}").map_err(crate::CliError::Stdout)
        }
    }
}

/// Every command of an admitted chat tells its pane when it is done; `admit` asks for it and
/// shows the answer.
async fn announce_rex_pane(
    router_root: Option<PathBuf>,
    context: &crate::CliContext,
    clock: &dyn router_clock::RuntimeClock,
) {
    let pane = RexPaneOfChat::from_environment(|name| context.env_var(name).map(OsString::from));
    if let Some(pane) = pane
        && let Ok(router_root) = crate::router_root_or_default(router_root)
    {
        pane.announce(&router_root, clock).await;
    }
}

/// What one `AdmitSession` exchange answered.
enum AdmitAnswer {
    Pending(PendingSessionAdmissionSummary),
    Admitted(AdmittedSessionSummary),
}

async fn admit_over_socket(
    socket: &std::path::Path,
    resolved: &ResolvedAdmission,
    selection: &AdmissionSelection,
    approval_id: Option<String>,
) -> Result<AdmitAnswer, SessionCommandError> {
    let workspace_id = selection.choice.workspace_id.as_str();
    let source = selection.choice.workspace_source;
    let uncertain = || SessionCommandError::RaiseUncertain {
        workspace: workspace_id.to_owned(),
        source_name: source.as_str(),
    };
    let request = OperatorRequest::AdmitSession {
        selection: Box::new(selection.clone()),
        session_id: resolved.session_id.clone(),
        workspace_id: workspace_id.to_owned(),
        harness: Some(resolved.harness.clone()),
        approval_id: approval_id.clone(),
    };
    let frames =
        send_operator_request_streaming(socket, request.clone(), ADMIT_REQUEST_DEADLINE, |_| {})
            .await
            .map_err(|error| match error {
                OperatorClientError::Connect(_) | OperatorClientError::HostNotRunning => {
                    SessionCommandError::Operator(error)
                }
                _ if approval_id.is_none() && source != WorkspaceSource::ExistingAdmission => {
                    uncertain()
                }
                _ => SessionCommandError::Operator(error),
            })?;
    let Some(OperatorFrame::Terminal(terminal)) = frames.last() else {
        return Err(SessionCommandError::Operator(
            OperatorClientError::MissingTerminal,
        ));
    };
    if terminal.request() != &request {
        return Err(SessionCommandError::Refused(
            "admission response does not match request".into(),
        ));
    }
    if matches!(
        terminal.workspace_reply(),
        Some(WorkspaceReply::RaiseUncertain {})
    ) {
        return Err(uncertain());
    }
    if terminal.classification() != TerminalClassification::Succeeded {
        return Err(SessionCommandError::Refused(terminal.message().to_owned()));
    }
    if let Some(pending) = terminal.pending_session_admission() {
        if pending.workspace_id != workspace_id
            || pending.session_id != resolved.session_id
            || pending.harness != resolved.harness
            || approval_id
                .as_ref()
                .is_some_and(|id| id != &pending.approval_id)
        {
            return Err(SessionCommandError::MissingSessionApproval);
        }
        return Ok(AdmitAnswer::Pending(pending.clone()));
    }
    terminal
        .admitted_session()
        .filter(|value| {
            value.workspace_id == workspace_id
                && value.session_id == resolved.session_id
                && value.harness == resolved.harness
        })
        .cloned()
        .map(AdmitAnswer::Admitted)
        .ok_or(SessionCommandError::MissingAdmittedSession)
}

/// Asks the running Host to admit the resolved chat and prints the result.
/// With `--wait`, a pending approval is read on `clock`'s schedule until the
/// Mac owner decides, and an approved one finishes the admission.
pub(crate) async fn run_session_admit<W: std::io::Write>(
    arguments: SessionAdmitArguments,
    context: &crate::CliContext,
    clock: &dyn router_clock::RuntimeClock,
    stdout: &mut W,
) -> Result<(), crate::CliError> {
    let resolved = resolve_admission(&arguments, |name| context.env_var(name))?;
    let rex_request = rex_binding_request(&arguments, &resolved, context);
    let router_root = crate::router_root_or_default(arguments.router_root.clone())?;
    let paths = HostCoordinationPaths::for_router_root(&router_root);
    let socket = paths.operator_socket();
    let explicit = arguments
        .workspace_id
        .as_ref()
        .map(|id| {
            id.parse()
                .map_err(|_| SessionCommandError::Usage("invalid workspace ID".into()))
        })
        .transpose()?;
    let selected = workspace::exchange(
        socket,
        WorkspaceAction::Select {
            session_id: resolved.session_id.clone(),
            harness: resolved.harness.clone(),
            workspace_id: explicit.clone(),
            approval_id: arguments
                .approval_id
                .as_ref()
                .map(|id| {
                    id.parse()
                        .map_err(|_| SessionCommandError::Usage("invalid approval ID".into()))
                })
                .transpose()?,
            cwd: workspace::canonical(std::path::Path::new("."))?,
        },
        ADMIT_REQUEST_DEADLINE,
    )
    .await;
    if arguments.json
        && let Err(SessionCommandError::Selection(reason)) = &selected
    {
        workspace::write_refusal(stdout, reason)?;
    }
    let WorkspaceReply::Selected { mut selection } = selected? else {
        return Err(SessionCommandError::MissingAdmittedSession.into());
    };
    if explicit.is_some_and(|id| id != selection.choice.workspace_id)
        || arguments.approval_id.is_some()
            != (selection.choice.workspace_source == WorkspaceSource::Approval)
    {
        return Err(SessionCommandError::Refused("workspace or approval mismatch".into()).into());
    }
    let answer =
        admit_over_socket(socket, &resolved, &selection, arguments.approval_id.clone()).await;
    if arguments.json
        && let Err(error @ SessionCommandError::RaiseUncertain { .. }) = &answer
    {
        writeln!(stdout,"{}",serde_json::json!({"stage":"raise","outcome":"uncertain","workspaceId":selection.choice.workspace_id,"workspaceSource":selection.choice.workspace_source,"message":error.to_string()})).map_err(SessionCommandError::Output)?;
    }
    let pending = match answer? {
        AdmitAnswer::Admitted(admitted) => {
            write_admission(
                stdout,
                &admitted,
                bind_after_admission(socket, rex_request, clock).await,
                arguments.json,
                selection.choice.workspace_source,
            )
            .map_err(SessionCommandError::Output)?;
            return Ok(());
        }
        AdmitAnswer::Pending(pending) => pending,
    };
    let approval_url = resolve_approval_origin(&router_root)
        .await
        .and_then(|origin| approval_link(&origin, &pending.approval_id));
    write_pending_admission(
        stdout,
        &pending,
        approval_url.as_deref(),
        arguments.json,
        arguments.wait,
        selection.choice.workspace_source,
    )
    .map_err(SessionCommandError::Output)?;
    stdout.flush().map_err(SessionCommandError::Output)?;
    if !arguments.wait {
        return Ok(());
    }
    let settled =
        crate::session_approval_wait::wait_for_owner(clock, &pending.approval_id, async |budget| {
            let request = OperatorRequest::SessionWorkspace {
                action: WorkspaceAction::Poll {
                    session_id: resolved.session_id.clone(),
                    harness: resolved.harness.clone(),
                    workspace_id: selection.choice.workspace_id.clone(),
                    approval_id: pending
                        .approval_id
                        .parse()
                        .map_err(|_| SessionCommandError::MissingSessionApproval)?,
                },
            };
            let terminal = request_operator_terminal(socket, request.clone(), clock, budget)
                .await
                .map_err(SessionCommandError::from)?;
            match workspace::read_reply(&request, &terminal)? {
                WorkspaceReply::Approval { approval }
                    if approval.approval_id == pending.approval_id
                        && approval.workspace_id == pending.workspace_id
                        && approval.action
                            == codex_router_host::SessionApprovalAction::SessionAdmission =>
                {
                    Ok(approval)
                }
                _ => Err(SessionCommandError::MissingSessionApproval.into()),
            }
        })
        .await?;
    let approval_id = if settled.standing == codex_router_host::SessionApprovalStanding::Used {
        settled.approval_id
    } else {
        crate::session_approval_wait::approved(settled)?
    };
    selection.choice.workspace_source = WorkspaceSource::Approval;
    match admit_over_socket(socket, &resolved, &selection, Some(approval_id)).await? {
        AdmitAnswer::Admitted(admitted) => {
            write_admission(
                stdout,
                &admitted,
                bind_after_admission(socket, rex_request, clock).await,
                arguments.json,
                WorkspaceSource::Approval,
            )
            .map_err(SessionCommandError::Output)?;
            Ok(())
        }
        // An approved id never raises another approval.
        AdmitAnswer::Pending(_) => Err(SessionCommandError::MissingAdmittedSession.into()),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AdmissionReport<'a, Summary> {
    #[serde(flatten)]
    summary: &'a Summary,
    #[serde(rename = "rex_bound", skip_serializing_if = "Option::is_none")]
    rex_bound: Option<bool>,
    #[serde(rename = "rex_reason", skip_serializing_if = "Option::is_none")]
    rex_reason: Option<&'a str>,
    workspace_source: WorkspaceSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    approval_url_warning: Option<String>,
}

/// A new chat waits for its Mac owner: print the approval, the owner's
/// Switchboard link, and the exact next command (or that this one waits).
fn write_pending_admission<W: std::io::Write>(
    stdout: &mut W,
    pending: &PendingSessionAdmissionSummary,
    approval_url: Result<&str, &SessionCommandError>,
    json: bool,
    waiting: bool,
    source: WorkspaceSource,
) -> std::io::Result<()> {
    if json {
        serde_json::to_writer(
            &mut *stdout,
            &AdmissionReport {
                summary: pending,
                rex_bound: None,
                rex_reason: None,
                workspace_source: source,
                approval_url: approval_url.ok(),
                approval_url_warning: approval_url.err().map(ToString::to_string),
            },
        )?;
        return writeln!(stdout);
    }
    writeln!(
        stdout,
        "Session {} needs this Mac's owner to approve it.",
        pending.session_id
    )?;
    writeln!(stdout, "  approval id:        {}", pending.approval_id)?;
    match approval_url {
        Ok(url) => writeln!(stdout, "  approve in Switchboard: {url}")?,
        Err(error) => writeln!(stdout, "  approve in Switchboard: unavailable ({error})")?,
    }
    writeln!(
        stdout,
        "  harness:            {} ({})",
        pending.harness, pending.endpoint_id
    )?;
    writeln!(stdout, "  workspace:          {}", pending.workspace_id)?;
    writeln!(stdout, "  expires at:         {}", pending.expires_at)?;
    writeln!(stdout, "  workspace source:   {}", source.as_str())?;
    if waiting {
        return writeln!(
            stdout,
            "Waiting for the owner's decision; this command will confirm the admission after approval."
        );
    }
    writeln!(
        stdout,
        "Approve the session admission card in Switchboard. The Host can then finish the admission automatically. To wait or confirm manually in this chat, run:\n  codex-router session admit --approval-id {} --wait --json",
        pending.approval_id
    )
}

fn write_admission<W: std::io::Write>(
    stdout: &mut W,
    admitted: &AdmittedSessionSummary,
    rex: Option<RexBinding>,
    json: bool,
    source: WorkspaceSource,
) -> std::io::Result<()> {
    if json {
        serde_json::to_writer(
            &mut *stdout,
            &AdmissionReport {
                summary: admitted,
                rex_bound: rex.as_ref().map(|rex| *rex == RexBinding::Bound),
                rex_reason: match &rex {
                    Some(RexBinding::NotBound { reason }) => Some(reason),
                    Some(RexBinding::Bound) | None => None,
                },
                workspace_source: source,
                approval_url: None,
                approval_url_warning: None,
            },
        )?;
        return writeln!(stdout);
    }
    match rex {
        Some(RexBinding::Bound) => writeln!(stdout, "rex_bound: true")?,
        Some(RexBinding::NotBound { reason }) => writeln!(stdout, "rex_bound: false ({reason})")?,
        None => {}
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
    writeln!(stdout, "  workspace source:   {}", source.as_str())?;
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

#[cfg(test)]
#[path = "session_admit_wait_test.rs"]
mod admit_wait_tests;
