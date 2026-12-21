//! `codex-router session request-full-access`: ask this Mac's owner to allow
//! one exact full-access start or elevation (`session_full_access`,
//! `initiative/D119` P1), print the owner's Switchboard link, and optionally
//! wait for the decision (D122). The approved id is then passed as
//! `fullAccessApprovalId` on that exact create or settings change, which
//! Central uses once.

use std::path::PathBuf;

use codex_router_host::{
    FullAccessTargetRequest, HostCoordinationPaths, OperatorRequest, SessionApprovalStanding,
    SessionApprovalSummary,
};

use crate::session_approval_wait::{
    CHECK_REQUEST_DEADLINE, approved, resolve_approval_origin, session_approval_over_socket,
    validate_approval_origin, wait_for_owner,
};
use crate::session_command_contract::SessionCommandError;

/// The flags of `codex-router session request-full-access`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FullAccessRequestArguments {
    pub(crate) workspace_id: String,
    pub(crate) harness: String,
    pub(crate) target: FullAccessTargetRequest,
    pub(crate) note: Option<String>,
    pub(crate) wait: bool,
    pub(crate) router_root: Option<PathBuf>,
    pub(crate) json: bool,
}

impl FullAccessRequestArguments {
    /// The request the flags name, or `None` when they ask for help.
    pub(crate) fn parse(arguments: Vec<String>) -> Result<Option<Self>, SessionCommandError> {
        let usage = |message: &str| SessionCommandError::Usage(message.to_owned());
        let mut workspace = None;
        let mut harness = None;
        let mut create = None;
        let mut elevate = None;
        let mut session = None;
        let mut note = None;
        let mut wait = false;
        let mut router_root = None;
        let mut json = false;
        let mut arguments = arguments.into_iter();
        while let Some(flag) = arguments.next() {
            let mut value = |name: &str| {
                arguments
                    .next()
                    .ok_or_else(|| usage(&format!("{name} needs a value")))
            };
            match flag.as_str() {
                "--help" | "-h" => return Ok(None),
                "--workspace" if workspace.is_none() => workspace = Some(value("--workspace")?),
                "--harness" if harness.is_none() => harness = Some(value("--harness")?),
                "--create" if create.is_none() => create = Some(value("--create")?),
                "--elevate" if elevate.is_none() => elevate = Some(value("--elevate")?),
                "--session" if session.is_none() => session = Some(value("--session")?),
                "--note" if note.is_none() => note = Some(value("--note")?),
                "--router-root" if router_root.is_none() => {
                    router_root = Some(PathBuf::from(value("--router-root")?));
                }
                "--wait" if !wait => wait = true,
                "--json" if !json => json = true,
                other => return Err(usage(&format!("unexpected argument {other:?}"))),
            }
        }
        let target = match (create, elevate, session) {
            (Some(operation_id), None, None) => FullAccessTargetRequest::Create { operation_id },
            (None, Some(central_session_id), Some(session_id)) => {
                FullAccessTargetRequest::Elevate {
                    central_session_id,
                    session_id,
                }
            }
            (None, Some(_), None) => {
                return Err(usage("--elevate needs --session <session-id>"));
            }
            _ => {
                return Err(usage(
                    "pass exactly one of --create <operation-id> or --elevate <central-session-id> --session <session-id>",
                ));
            }
        };
        Ok(Some(Self {
            workspace_id: workspace.ok_or_else(|| usage("--workspace is required"))?,
            harness: harness.unwrap_or_else(|| "claude".to_owned()),
            target,
            note,
            wait,
            router_root,
            json,
        }))
    }
}

/// Raises the owner's approval through the running Host, prints it with its
/// Switchboard link and, with `--wait`, its decision.
pub(crate) async fn run_request_full_access<W: std::io::Write>(
    arguments: FullAccessRequestArguments,
    clock: &dyn router_clock::RuntimeClock,
    stdout: &mut W,
) -> Result<(), crate::CliError> {
    let router_root = crate::router_root_or_default(arguments.router_root.clone())?;
    let paths = HostCoordinationPaths::for_router_root(&router_root);
    let socket = paths.operator_socket();
    let origin = if arguments.json {
        None
    } else {
        Some(validate_approval_origin(
            &resolve_approval_origin(&router_root).await?,
        )?)
    };
    let raised = session_approval_over_socket(
        socket,
        OperatorRequest::RequestFullAccess {
            workspace_id: arguments.workspace_id.clone(),
            harness: arguments.harness.clone(),
            target: arguments.target.clone(),
            note: arguments.note.clone(),
        },
        clock,
        CHECK_REQUEST_DEADLINE,
    )
    .await?;
    if let Some(origin) = origin {
        let approval_url = format!("{origin}/approvals/{}", raised.approval_id);
        write_raised(stdout, &raised, &arguments, &approval_url)
            .map_err(SessionCommandError::Output)?;
    } else {
        write_approval_json(stdout, &raised).map_err(SessionCommandError::Output)?;
    }
    stdout.flush().map_err(SessionCommandError::Output)?;
    if !arguments.wait || raised.standing.is_settled() {
        return Ok(());
    }
    let settled = wait_for_owner(clock, &raised.approval_id, async |budget| {
        session_approval_over_socket(
            socket,
            OperatorRequest::CheckSessionApproval {
                approval_id: raised.approval_id.clone(),
            },
            clock,
            budget,
        )
        .await
        .map_err(Into::into)
    })
    .await?;
    if arguments.json {
        write_approval_json(stdout, &settled).map_err(SessionCommandError::Output)?;
    }
    let approval_id = approved(settled)?;
    if !arguments.json {
        writeln!(
            stdout,
            "Approved. Pass fullAccessApprovalId {approval_id} on that exact {}; Central uses it once.",
            target_label(&arguments.target)
        )
        .map_err(SessionCommandError::Output)?;
    }
    Ok(())
}

fn target_label(target: &FullAccessTargetRequest) -> &'static str {
    match target {
        FullAccessTargetRequest::Create { .. } => "conversation_create",
        FullAccessTargetRequest::Elevate { .. } => "conversation_settings_set",
    }
}

fn write_approval_json<W: std::io::Write>(
    stdout: &mut W,
    approval: &SessionApprovalSummary,
) -> std::io::Result<()> {
    serde_json::to_writer(&mut *stdout, approval)?;
    writeln!(stdout)
}

fn write_raised<W: std::io::Write>(
    stdout: &mut W,
    raised: &SessionApprovalSummary,
    arguments: &FullAccessRequestArguments,
    approval_url: &str,
) -> std::io::Result<()> {
    let what = match &arguments.target {
        FullAccessTargetRequest::Create { operation_id } => {
            format!("start {operation_id} in full access")
        }
        FullAccessTargetRequest::Elevate { session_id, .. } => {
            format!("move session {session_id} into full access")
        }
    };
    writeln!(stdout, "This Mac's owner must approve: {what}.")?;
    writeln!(stdout, "  approval id:        {}", raised.approval_id)?;
    writeln!(stdout, "  approve in Switchboard: {approval_url}")?;
    writeln!(stdout, "  workspace:          {}", raised.workspace_id)?;
    writeln!(stdout, "  expires at:         {}", raised.expires_at)?;
    match (raised.standing, arguments.wait) {
        (SessionApprovalStanding::Pending, true) => {
            writeln!(stdout, "Waiting for the owner's decision.")
        }
        (SessionApprovalStanding::Pending, false) => writeln!(
            stdout,
            "Once approved, pass fullAccessApprovalId {} on that exact {}.",
            raised.approval_id,
            target_label(&arguments.target)
        ),
        (standing, _) => writeln!(stdout, "  standing:           {standing:?}"),
    }
}

#[cfg(test)]
#[path = "session_full_access_command_test.rs"]
mod tests;
