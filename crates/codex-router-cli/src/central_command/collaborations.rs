//! `codex-router central collaboration <propose|accept|revoke|list|invite-thread|revoke-thread|list-threads>`.
use std::io::Write;

use central_person_link_client::{
    PersonLinkClient,
    collaborations::{
        CollaborationPageLimit, LinkCallRefusal, RequestId, SharedThreadCursor,
        SharedThreadInvitationView, ThreadId, WorkspaceCollaborationAnswer,
        WorkspaceCollaborationId, WorkspaceCollaborationOperation, WorkspaceCollaborationOutcome,
        WorkspaceCollaborationRefusal, WorkspaceCollaborationResult, WorkspaceCollaborationState,
        WorkspaceCollaborationView, WorkspaceId,
    },
};
use clap::{Args, Subcommand};
use router_clock::RuntimeClock;
use serde::Serialize;
use uuid::{NoContext, Timestamp, Uuid};

use super::{CentralCommandError, arguments::FleetTargetArguments};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CollaborationExit {
    #[error("Central completed the workspace collaboration operation")]
    Done,
    #[error("Central refused the workspace collaboration operation")]
    Refused,
    #[error("Central reported a conflict while applying the workspace collaboration operation")]
    Conflict,
    #[error("Central is temporarily unavailable")]
    Unavailable,
    #[error("Central workspace collaboration outcome is unknown")]
    Unknown,
}

impl CollaborationExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Done => 0,
            Self::Refused => 3,
            Self::Conflict => 4,
            Self::Unavailable => 5,
            Self::Unknown => 6,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CollaborationCommand {
    Propose(ProposeArguments),
    Accept(AcceptArguments),
    Revoke(RevokeArguments),
    List(ListCollaborationsArguments),
    InviteThread(ThreadInvitationArguments),
    RevokeThread(ThreadInvitationArguments),
    ListThreads(ListSharedThreadsArguments),
}

impl CollaborationCommand {
    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        match self {
            Self::Propose(args) => &args.fleet,
            Self::Accept(args) => &args.fleet,
            Self::Revoke(args) => &args.fleet,
            Self::List(args) => &args.fleet,
            Self::InviteThread(args) | Self::RevokeThread(args) => &args.fleet,
            Self::ListThreads(args) => &args.fleet,
        }
    }

    fn json(&self) -> bool {
        match self {
            Self::Propose(args) => args.json,
            Self::Accept(args) => args.json,
            Self::Revoke(args) => args.json,
            Self::List(args) => args.json,
            Self::InviteThread(args) | Self::RevokeThread(args) => args.json,
            Self::ListThreads(args) => args.json,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum CollaborationAction {
    /// Propose a bilateral collaboration between two workspaces.
    Propose(ProposeArguments),
    /// Accept a proposed bilateral collaboration as the peer workspace.
    Accept(AcceptArguments),
    /// Revoke a proposed or active bilateral collaboration.
    Revoke(RevokeArguments),
    /// List bilateral collaborations involving a workspace.
    List(ListCollaborationsArguments),
    /// Explicitly invite a collaborating peer workspace to a host-workspace thread.
    InviteThread(ThreadInvitationArguments),
    /// Revoke an existing shared-thread invitation.
    RevokeThread(ThreadInvitationArguments),
    /// List active shared-thread invitations for a workspace.
    ListThreads(ListSharedThreadsArguments),
}

impl CollaborationAction {
    pub(super) fn into_command(self) -> CollaborationCommand {
        match self {
            Self::Propose(args) => CollaborationCommand::Propose(args),
            Self::Accept(args) => CollaborationCommand::Accept(args),
            Self::Revoke(args) => CollaborationCommand::Revoke(args),
            Self::List(args) => CollaborationCommand::List(args),
            Self::InviteThread(args) => CollaborationCommand::InviteThread(args),
            Self::RevokeThread(args) => CollaborationCommand::RevokeThread(args),
            Self::ListThreads(args) => CollaborationCommand::ListThreads(args),
        }
    }
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ProposeArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub peer_workspace_id: WorkspaceId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct AcceptArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "COLLABORATION_ID", value_parser = parse_collaboration_id)]
    pub collaboration_id: WorkspaceCollaborationId,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct RevokeArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "COLLABORATION_ID", value_parser = parse_collaboration_id)]
    pub collaboration_id: WorkspaceCollaborationId,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListCollaborationsArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    #[arg(long, value_name = "STATE", value_parser = parse_collaboration_state)]
    pub state: Option<WorkspaceCollaborationState>,
    #[arg(long, value_name = "LIMIT", value_parser = parse_page_limit, default_value = "50")]
    pub limit: CollaborationPageLimit,
    #[arg(long, value_name = "COLLABORATION_ID", value_parser = parse_collaboration_id)]
    pub after: Option<WorkspaceCollaborationId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ThreadInvitationArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub host_workspace_id: WorkspaceId,
    #[arg(long, value_name = "THREAD_ID", value_parser = parse_thread_id)]
    pub thread_id: ThreadId,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub invited_workspace_id: WorkspaceId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListSharedThreadsArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub peer_workspace_id: Option<WorkspaceId>,
    #[arg(long, value_name = "LIMIT", value_parser = parse_page_limit, default_value = "50")]
    pub limit: CollaborationPageLimit,
    #[arg(
        long,
        value_name = "THREAD_ID",
        value_parser = parse_thread_id,
        requires_all = ["after_host_workspace_id", "after_invited_workspace_id"]
    )]
    pub after_thread_id: Option<ThreadId>,
    #[arg(
        long,
        value_name = "WORKSPACE_ID",
        value_parser = parse_workspace_id,
        requires_all = ["after_thread_id", "after_invited_workspace_id"]
    )]
    pub after_host_workspace_id: Option<WorkspaceId>,
    #[arg(
        long,
        value_name = "WORKSPACE_ID",
        value_parser = parse_workspace_id,
        requires_all = ["after_thread_id", "after_host_workspace_id"]
    )]
    pub after_invited_workspace_id: Option<WorkspaceId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum CollaborationOutcomeReport<'a> {
    LinkRefused {
        reason: LinkCallRefusal,
    },
    PossiblyApplied {
        request_id: &'a RequestId,
        cause: &'a str,
    },
    OutcomeUnknown {
        request_id: &'a RequestId,
    },
}

fn operation_request_id(operation: &WorkspaceCollaborationOperation) -> Option<RequestId> {
    match operation {
        WorkspaceCollaborationOperation::Propose { request_id, .. }
        | WorkspaceCollaborationOperation::Accept { request_id, .. }
        | WorkspaceCollaborationOperation::Revoke { request_id, .. }
        | WorkspaceCollaborationOperation::InviteWorkspaceToThread { request_id, .. }
        | WorkspaceCollaborationOperation::RevokeSharedThreadInvitation { request_id, .. } => {
            Some(request_id.clone())
        }
        WorkspaceCollaborationOperation::List { .. }
        | WorkspaceCollaborationOperation::ListSharedThreads { .. } => None,
    }
}

pub(super) async fn run(
    command: CollaborationCommand,
    client: &mut PersonLinkClient,
    clock: &dyn RuntimeClock,
    stdout: &mut impl Write,
) -> Result<CollaborationExit, CentralCommandError> {
    let json_output = command.json();
    let operation = build_operation(command, clock)?;
    let mutation_request_id = operation_request_id(&operation);
    let outcome = client.workspace_collaboration(operation).await?;
    let status = match outcome {
        WorkspaceCollaborationOutcome::Reply(WorkspaceCollaborationResult::OutcomeUnknown {}) => {
            if let Some(request_id) = mutation_request_id.as_ref() {
                if json_output {
                    serde_json::to_writer(
                        &mut *stdout,
                        &CollaborationOutcomeReport::OutcomeUnknown { request_id },
                    )?;
                    writeln!(stdout)?;
                } else {
                    writeln!(stdout, "Outcome unknown for request {request_id}.")?;
                    writeln!(
                        stdout,
                        "Retry with the same request ID: --request-id {request_id}"
                    )?;
                }
            } else if json_output {
                serde_json::to_writer(
                    &mut *stdout,
                    &WorkspaceCollaborationResult::OutcomeUnknown {},
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(stdout, "Central collaboration outcome is unknown.")?;
            }
            CollaborationExit::Unknown
        }
        WorkspaceCollaborationOutcome::Reply(result) => {
            let status = match &result {
                WorkspaceCollaborationResult::Done { .. } => CollaborationExit::Done,
                WorkspaceCollaborationResult::Refused { .. } => CollaborationExit::Refused,
                WorkspaceCollaborationResult::Conflict {} => CollaborationExit::Conflict,
                WorkspaceCollaborationResult::CentralUnavailable {} => {
                    CollaborationExit::Unavailable
                }
                WorkspaceCollaborationResult::OutcomeUnknown {} => CollaborationExit::Unknown,
            };
            if json_output {
                serde_json::to_writer(&mut *stdout, &result)?;
                writeln!(stdout)?;
            } else {
                write_human_result(&result, stdout)?;
            }
            status
        }
        WorkspaceCollaborationOutcome::Refused { reason } => {
            if json_output {
                serde_json::to_writer(
                    &mut *stdout,
                    &CollaborationOutcomeReport::LinkRefused { reason },
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(
                    stdout,
                    "Central refused the request: {}. The operation was not applied.",
                    link_refusal_text(reason)
                )?;
            }
            CollaborationExit::Refused
        }
        WorkspaceCollaborationOutcome::PossiblyApplied { request_id, cause } => {
            let cause_text = cause.to_string();
            if json_output {
                serde_json::to_writer(
                    &mut *stdout,
                    &CollaborationOutcomeReport::PossiblyApplied {
                        request_id: &request_id,
                        cause: &cause_text,
                    },
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(
                    stdout,
                    "Outcome unknown (possibly applied) for request {request_id}. Cause: {cause_text}."
                )?;
                writeln!(
                    stdout,
                    "Retry with the same request ID: --request-id {request_id}"
                )?;
            }
            CollaborationExit::Unknown
        }
    };
    stdout.flush()?;
    Ok(status)
}

fn link_refusal_text(reason: LinkCallRefusal) -> String {
    match reason {
        LinkCallRefusal::UnknownCall => "unknown call".to_owned(),
        LinkCallRefusal::WrongTarget => "wrong target".to_owned(),
        LinkCallRefusal::NotPermitted => "not permitted".to_owned(),
        LinkCallRefusal::AuthorityLapsed { cause } => format!("authority lapsed ({cause:?})"),
        LinkCallRefusal::SessionProofNotAccepted => "session proof was not accepted".to_owned(),
        LinkCallRefusal::CentralFault => "the call was rolled back or declined".to_owned(),
    }
}

fn build_operation(
    command: CollaborationCommand,
    clock: &dyn RuntimeClock,
) -> Result<WorkspaceCollaborationOperation, CentralCommandError> {
    let request_id = |supplied: Option<RequestId>| match supplied {
        Some(id) => Ok(id),
        None => mint_request_id(clock),
    };
    Ok(match command {
        CollaborationCommand::Propose(args) => WorkspaceCollaborationOperation::Propose {
            request_id: request_id(args.request_id)?,
            proposing_workspace_id: args.workspace_id,
            peer_workspace_id: args.peer_workspace_id,
        },
        CollaborationCommand::Accept(args) => WorkspaceCollaborationOperation::Accept {
            request_id: request_id(args.request_id)?,
            collaboration_id: args.collaboration_id,
            accepting_workspace_id: args.workspace_id,
        },
        CollaborationCommand::Revoke(args) => WorkspaceCollaborationOperation::Revoke {
            request_id: request_id(args.request_id)?,
            collaboration_id: args.collaboration_id,
            revoking_workspace_id: args.workspace_id,
        },
        CollaborationCommand::List(args) => WorkspaceCollaborationOperation::List {
            workspace_id: args.workspace_id,
            state: args.state,
            limit: args.limit,
            after_collaboration_id: args.after,
        },
        CollaborationCommand::InviteThread(args) => {
            WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                request_id: request_id(args.request_id)?,
                host_workspace_id: args.host_workspace_id,
                thread_id: args.thread_id,
                invited_workspace_id: args.invited_workspace_id,
            }
        }
        CollaborationCommand::RevokeThread(args) => {
            WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
                request_id: request_id(args.request_id)?,
                host_workspace_id: args.host_workspace_id,
                thread_id: args.thread_id,
                invited_workspace_id: args.invited_workspace_id,
            }
        }
        CollaborationCommand::ListThreads(args) => {
            let after = match (
                args.after_thread_id,
                args.after_host_workspace_id,
                args.after_invited_workspace_id,
            ) {
                (None, None, None) => None,
                (Some(thread_id), Some(host_workspace_id), Some(invited_workspace_id)) => {
                    Some(SharedThreadCursor {
                        thread_id,
                        host_workspace_id,
                        invited_workspace_id,
                    })
                }
                _ => {
                    return Err(CentralCommandError::Arguments(
                        "shared-thread cursor requires all three of --after-thread-id, --after-host-workspace-id, and --after-invited-workspace-id".to_owned(),
                    ));
                }
            };
            WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id: args.workspace_id,
                peer_workspace_id: args.peer_workspace_id,
                limit: args.limit,
                after,
            }
        }
    })
}

fn mint_request_id(clock: &dyn RuntimeClock) -> Result<RequestId, CentralCommandError> {
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    let id = Uuid::new_v7(Timestamp::from_unix(NoContext, millis / 1_000, nanos));
    RequestId::try_from(id.to_string()).map_err(|_| CentralCommandError::OperationId)
}

fn write_human_result(
    result: &WorkspaceCollaborationResult,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    match result {
        WorkspaceCollaborationResult::Done { answer } => match answer {
            WorkspaceCollaborationAnswer::Proposed { collaboration, .. } => {
                writeln!(stdout, "Proposed collaboration:")?;
                write_collaboration(collaboration, stdout)?;
            }
            WorkspaceCollaborationAnswer::Accepted { collaboration, .. } => {
                writeln!(stdout, "Accepted collaboration:")?;
                write_collaboration(collaboration, stdout)?;
            }
            WorkspaceCollaborationAnswer::Revoked { collaboration, .. } => {
                writeln!(stdout, "Revoked collaboration:")?;
                write_collaboration(collaboration, stdout)?;
            }
            WorkspaceCollaborationAnswer::Listed { collaborations, .. } => {
                if collaborations.is_empty() {
                    writeln!(stdout, "No collaborations.")?;
                } else {
                    for (index, item) in collaborations.iter().enumerate() {
                        if index > 0 {
                            writeln!(stdout)?;
                        }
                        write_collaboration(item, stdout)?;
                    }
                }
            }
            WorkspaceCollaborationAnswer::SharedThreadInvited { invitation, .. } => {
                writeln!(stdout, "Shared thread invitation created:")?;
                write_invitation(invitation, stdout)?;
            }
            WorkspaceCollaborationAnswer::SharedThreadInvitationRevoked {
                host_workspace_id,
                thread_id,
                invited_workspace_id,
                ..
            } => {
                writeln!(
                    stdout,
                    "Revoked shared thread {thread_id} (host {host_workspace_id}, invited {invited_workspace_id})."
                )?;
            }
            WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. } => {
                if invitations.is_empty() {
                    writeln!(stdout, "No shared threads.")?;
                } else {
                    for (index, item) in invitations.iter().enumerate() {
                        if index > 0 {
                            writeln!(stdout)?;
                        }
                        write_invitation(item, stdout)?;
                    }
                }
            }
        },
        WorkspaceCollaborationResult::Refused { refusal } => {
            writeln!(
                stdout,
                "Central refused the collaboration request: {}.",
                refusal_text(refusal)
            )?;
        }
        WorkspaceCollaborationResult::Conflict {} => {
            writeln!(stdout, "Central reported a conflict.")?;
        }
        WorkspaceCollaborationResult::CentralUnavailable {} => {
            writeln!(stdout, "Central is temporarily unavailable.")?;
        }
        WorkspaceCollaborationResult::OutcomeUnknown {} => {
            writeln!(stdout, "Central collaboration outcome is unknown.")?;
        }
    }
    Ok(())
}

fn write_collaboration(
    view: &WorkspaceCollaborationView,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(stdout, "Collaboration ID: {}", view.collaboration_id())?;
    writeln!(stdout, "State: {}", view.state().as_str())?;
    writeln!(
        stdout,
        "Workspaces: {} <-> {}",
        view.workspace_a_id(),
        view.workspace_b_id()
    )?;
    writeln!(stdout, "Proposed By: {}", view.proposed_by_workspace_id())?;
    if let Some(accepted_by) = view.accepted_by_workspace_id() {
        writeln!(stdout, "Accepted By: {accepted_by}")?;
    }
    if let Some(revoked_by) = view.revoked_by_workspace_id() {
        writeln!(stdout, "Revoked By: {revoked_by}")?;
    }
    Ok(())
}

fn write_invitation(
    invitation: &SharedThreadInvitationView,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(stdout, "Thread ID: {}", invitation.thread_id())?;
    writeln!(stdout, "Host Workspace: {}", invitation.host_workspace_id())?;
    writeln!(
        stdout,
        "Invited Workspace: {}",
        invitation.invited_workspace_id()
    )?;
    writeln!(
        stdout,
        "Collaboration ID: {}",
        invitation.collaboration_id()
    )?;
    Ok(())
}

fn refusal_text(refusal: &WorkspaceCollaborationRefusal) -> String {
    match refusal {
        WorkspaceCollaborationRefusal::PersonCallerRequired {} => {
            "a signed-in person caller is required".to_owned()
        }
        WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed { workspace_id } => {
            format!("workspace {workspace_id} cannot collaborate with itself")
        }
        WorkspaceCollaborationRefusal::WorkspaceNotInPair { workspace_id } => {
            format!("workspace {workspace_id} is not part of this collaboration")
        }
        WorkspaceCollaborationRefusal::ProposerCannotSelfApprove {
            proposing_workspace_id,
        } => {
            format!("proposing workspace {proposing_workspace_id} cannot self-approve")
        }
        WorkspaceCollaborationRefusal::CollaborationAlreadyProposed { collaboration_id } => {
            format!("collaboration {collaboration_id} is already proposed")
        }
        WorkspaceCollaborationRefusal::CollaborationAlreadyActive { collaboration_id } => {
            format!("collaboration {collaboration_id} is already active")
        }
        WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked { collaboration_id } => {
            format!("collaboration {collaboration_id} is already revoked")
        }
        WorkspaceCollaborationRefusal::CollaborationNotFound { collaboration_id } => {
            format!("collaboration {collaboration_id} was not found")
        }
        WorkspaceCollaborationRefusal::CollaborationNotActive {
            workspace_a_id,
            workspace_b_id,
            ..
        } => {
            format!("collaboration between {workspace_a_id} and {workspace_b_id} is not active")
        }
        WorkspaceCollaborationRefusal::WorkspaceAuthorityDenied { workspace_id } => {
            format!("authority denied for workspace {workspace_id}")
        }
        WorkspaceCollaborationRefusal::WorkspaceNotFound { workspace_id } => {
            format!("workspace {workspace_id} was not found")
        }
        WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
            host_workspace_id,
            thread_id,
        } => {
            format!("thread {thread_id} does not exist in host workspace {host_workspace_id}")
        }
        WorkspaceCollaborationRefusal::SharedThreadAlreadyInvited {
            thread_id,
            invited_workspace_id,
        } => {
            format!("thread {thread_id} is already shared with workspace {invited_workspace_id}")
        }
        WorkspaceCollaborationRefusal::SharedThreadInvitationNotFound {
            thread_id,
            invited_workspace_id,
        } => {
            format!(
                "no shared-thread invitation for thread {thread_id} and workspace {invited_workspace_id}"
            )
        }
        WorkspaceCollaborationRefusal::RequestIdReused {} => {
            "request ID was reused for a different operation".to_owned()
        }
    }
}

fn parse_workspace_id(value: &str) -> Result<WorkspaceId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 workspace ID".to_owned())
}

fn parse_collaboration_id(value: &str) -> Result<WorkspaceCollaborationId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 collaboration ID".to_owned())
}

fn parse_thread_id(value: &str) -> Result<ThreadId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 thread ID".to_owned())
}

fn parse_request_id(value: &str) -> Result<RequestId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 request ID".to_owned())
}

fn parse_collaboration_state(value: &str) -> Result<WorkspaceCollaborationState, String> {
    WorkspaceCollaborationState::from_stored(value)
        .ok_or_else(|| "use proposed, active or revoked".to_owned())
}

fn parse_page_limit(value: &str) -> Result<CollaborationPageLimit, String> {
    let raw: u16 = value
        .parse()
        .map_err(|_| "use an integer page limit between 1 and 100".to_owned())?;
    CollaborationPageLimit::new(raw).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "collaborations_test.rs"]
mod tests;
