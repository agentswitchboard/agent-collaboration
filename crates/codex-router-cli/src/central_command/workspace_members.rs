//! `central workspace add-member | update-member-role | remove-member | leave |
//! join-as-owner | members` (`workspace-collaboration/DEL-04`).
//!
//! Every write carries an `--operation-id`, minted when omitted and printed when the outcome
//! is unknown, so the same write can be retried; Central answers an exact retry with its
//! retained reply. `members --json` prints one page exactly as Central's `membersPage`
//! reply, whose `next` cursor continues with `--after`; text output walks every page.
use std::io::Write;

use central_person_link_client::{
    PersonLinkClient,
    memberships::{
        LinkCallRefusal, MembershipCursor, MembershipState, PersonId, PersonWorkspacePageLimit,
        RequestId, WorkspaceId, WorkspaceMemberRecord, WorkspaceMembershipOutcome,
        WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceMembershipRequest,
        WorkspaceRole, write_operation_id,
    },
};
use clap::Args;
use router_clock::RuntimeClock;
use serde::Serialize;

use super::{
    CentralCommandError,
    arguments::{FleetTargetArguments, parse_workspace_id},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorkspaceMembershipExit {
    #[error("Central completed the workspace membership operation")]
    Done,
    #[error("Central refused the workspace membership operation")]
    Refused,
    #[error("Central workspace membership outcome is unknown")]
    Unknown,
}

impl WorkspaceMembershipExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Done => 0,
            Self::Refused => 3,
            Self::Unknown => 6,
        }
    }
}

/// One `central workspace` membership command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceMembershipCommand {
    AddMember(MemberRoleArguments),
    UpdateMemberRole(MemberRoleArguments),
    RemoveMember(MemberArguments),
    Leave(WorkspaceWriteArguments),
    JoinAsOwner(WorkspaceWriteArguments),
    Members(MembersArguments),
}

impl WorkspaceMembershipCommand {
    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        &self.output().fleet
    }

    fn output(&self) -> &MembershipOutput {
        match self {
            Self::AddMember(args) | Self::UpdateMemberRole(args) => &args.member.write.output,
            Self::RemoveMember(args) => &args.write.output,
            Self::Leave(args) | Self::JoinAsOwner(args) => &args.output,
            Self::Members(args) => &args.output,
        }
    }
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MembershipOutput {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// The workspace.
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: WorkspaceId,
    /// Print one JSON result document.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceWriteArguments {
    #[command(flatten)]
    pub output: MembershipOutput,
    /// Reuse this operation ID to retry a write whose outcome is unknown.
    #[arg(long, value_name = "OPERATION_ID", value_parser = parse_operation_id)]
    pub operation_id: Option<RequestId>,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MemberArguments {
    #[command(flatten)]
    pub write: WorkspaceWriteArguments,
    /// The person whose membership changes.
    #[arg(long, value_name = "PERSON_ID", value_parser = parse_person_id)]
    pub person_id: PersonId,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MemberRoleArguments {
    #[command(flatten)]
    pub member: MemberArguments,
    /// The workspace role: manager or operator.
    #[arg(long, value_name = "ROLE", value_parser = parse_role)]
    pub role: WorkspaceRole,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct MembersArguments {
    #[command(flatten)]
    pub output: MembershipOutput,
    /// Continue a walk: the previous page's `next` object, as printed by `--json`
    /// (`{"workspaceId":…,"membershipId":…}`). Central refuses a cursor from
    /// another workspace.
    #[arg(long, value_name = "CURSOR_JSON", value_parser = parse_membership_cursor)]
    pub after: Option<MembershipCursor>,
    /// Members per page, 1 to 100.
    #[arg(long, value_name = "COUNT", default_value = "100", value_parser = parse_page_limit)]
    pub limit: PersonWorkspacePageLimit,
}

fn parse_membership_cursor(value: &str) -> Result<MembershipCursor, String> {
    serde_json::from_str(value).map_err(|error| {
        format!(
            "use the `next` object of a members page, \
             {{\"workspaceId\":…,\"membershipId\":…}}: {error}"
        )
    })
}

fn parse_page_limit(value: &str) -> Result<PersonWorkspacePageLimit, String> {
    value
        .parse::<u16>()
        .ok()
        .and_then(|limit| PersonWorkspacePageLimit::try_from(limit).ok())
        .ok_or_else(|| "use a page size from 1 to 100".to_owned())
}

fn parse_operation_id(value: &str) -> Result<RequestId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 operation ID".to_owned())
}

fn parse_person_id(value: &str) -> Result<PersonId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 person ID".to_owned())
}

fn parse_role(value: &str) -> Result<WorkspaceRole, String> {
    match value {
        "manager" => Ok(WorkspaceRole::WorkspaceManager),
        "operator" => Ok(WorkspaceRole::WorkspaceOperator),
        _ => Err("use manager or operator".to_owned()),
    }
}

/// How the CLI reports an outcome Central did not answer itself.
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum MembershipOutcomeReport<'a> {
    LinkRefused {
        reason: LinkCallRefusal,
    },
    PossiblyApplied {
        operation_id: &'a RequestId,
        cause: &'a str,
    },
}

/// Runs one membership command and prints its answer.
pub(super) async fn run(
    command: WorkspaceMembershipCommand,
    client: &mut PersonLinkClient,
    clock: &dyn RuntimeClock,
    stdout: &mut impl Write,
) -> Result<WorkspaceMembershipExit, CentralCommandError> {
    let json = command.output().json;
    let status = match command {
        WorkspaceMembershipCommand::Members(args) => {
            // The cursor goes to Central as given, workspace included, so a
            // cursor from another workspace is Central's to refuse.
            let first = WorkspaceMembershipRequest::ListMembers {
                workspace_id: args.output.workspace_id,
                after: args.after,
                limit: args.limit,
            };
            if json {
                // One page, printed as Central's own `membersPage` reply.
                write_outcome(client.workspace_membership(first).await?, true, stdout)?
            } else {
                list_members(first, client, stdout).await?
            }
        }
        write => {
            let request = write_request(write, clock)?;
            let outcome = client.workspace_membership(request).await?;
            write_outcome(outcome, json, stdout)?
        }
    };
    stdout.flush()?;
    Ok(status)
}

fn write_request(
    command: WorkspaceMembershipCommand,
    clock: &dyn RuntimeClock,
) -> Result<WorkspaceMembershipRequest, CentralCommandError> {
    let operation_id = |supplied: Option<RequestId>| match supplied {
        Some(id) => Ok(id),
        None => mint_operation_id(clock),
    };
    Ok(match command {
        WorkspaceMembershipCommand::AddMember(args) => WorkspaceMembershipRequest::AddMember {
            operation_id: operation_id(args.member.write.operation_id)?,
            workspace_id: args.member.write.output.workspace_id,
            target_person_id: args.member.person_id,
            role: args.role,
        },
        WorkspaceMembershipCommand::UpdateMemberRole(args) => {
            WorkspaceMembershipRequest::UpdateMemberRole {
                operation_id: operation_id(args.member.write.operation_id)?,
                workspace_id: args.member.write.output.workspace_id,
                target_person_id: args.member.person_id,
                role: args.role,
            }
        }
        WorkspaceMembershipCommand::RemoveMember(args) => {
            WorkspaceMembershipRequest::RemoveMember {
                operation_id: operation_id(args.write.operation_id)?,
                workspace_id: args.write.output.workspace_id,
                target_person_id: args.person_id,
            }
        }
        WorkspaceMembershipCommand::Leave(args) => WorkspaceMembershipRequest::LeaveWorkspace {
            operation_id: operation_id(args.operation_id)?,
            workspace_id: args.output.workspace_id,
        },
        WorkspaceMembershipCommand::JoinAsOwner(args) => {
            WorkspaceMembershipRequest::JoinWorkspaceAsOwner {
                operation_id: operation_id(args.operation_id)?,
                workspace_id: args.output.workspace_id,
            }
        }
        WorkspaceMembershipCommand::Members(_) => {
            return Err(CentralCommandError::InvalidInput(
                "members is a read and carries no operation",
            ));
        }
    })
}

fn mint_operation_id(clock: &dyn RuntimeClock) -> Result<RequestId, CentralCommandError> {
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    let id = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        millis / 1_000,
        nanos,
    ));
    RequestId::try_from(id.to_string()).map_err(|_| CentralCommandError::OperationId)
}

fn write_outcome(
    outcome: WorkspaceMembershipOutcome,
    json: bool,
    stdout: &mut impl Write,
) -> Result<WorkspaceMembershipExit, CentralCommandError> {
    match outcome {
        WorkspaceMembershipOutcome::Reply(reply) => {
            if json {
                serde_json::to_writer(&mut *stdout, &reply)?;
                writeln!(stdout)?;
            } else {
                write_human_reply(&reply, stdout)?;
            }
            Ok(match reply {
                WorkspaceMembershipReply::Refused { .. } => WorkspaceMembershipExit::Refused,
                WorkspaceMembershipReply::Member { .. }
                | WorkspaceMembershipReply::Removed { .. }
                | WorkspaceMembershipReply::Left { .. }
                | WorkspaceMembershipReply::MembersPage { .. } => WorkspaceMembershipExit::Done,
            })
        }
        WorkspaceMembershipOutcome::Refused { reason } => {
            if json {
                serde_json::to_writer(
                    &mut *stdout,
                    &MembershipOutcomeReport::LinkRefused { reason },
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(
                    stdout,
                    "Central refused the request ({reason:?}). The operation was not applied."
                )?;
            }
            Ok(WorkspaceMembershipExit::Refused)
        }
        WorkspaceMembershipOutcome::PossiblyApplied {
            operation_id,
            cause,
        } => {
            let cause = cause.to_string();
            if json {
                serde_json::to_writer(
                    &mut *stdout,
                    &MembershipOutcomeReport::PossiblyApplied {
                        operation_id: &operation_id,
                        cause: &cause,
                    },
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(
                    stdout,
                    "Outcome unknown (possibly applied) for operation {operation_id}. Cause: {cause}."
                )?;
                writeln!(
                    stdout,
                    "Retry with the same operation ID: --operation-id {operation_id}"
                )?;
            }
            Ok(WorkspaceMembershipExit::Unknown)
        }
    }
}

/// The text listing: reads every page from `first` on; the cursor must move forward.
async fn list_members(
    first: WorkspaceMembershipRequest,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<WorkspaceMembershipExit, CentralCommandError> {
    let WorkspaceMembershipRequest::ListMembers {
        workspace_id,
        mut after,
        limit,
    } = first
    else {
        return Err(CentralCommandError::InvalidInput(
            "members lists with a ListMembers request",
        ));
    };
    let mut members = Vec::new();
    loop {
        let request = WorkspaceMembershipRequest::ListMembers {
            workspace_id: workspace_id.clone(),
            after: after.clone(),
            limit,
        };
        debug_assert!(write_operation_id(&request).is_none());
        match client.workspace_membership(request).await? {
            WorkspaceMembershipOutcome::Reply(WorkspaceMembershipReply::MembersPage {
                members: page,
                next,
            }) => {
                members.extend(page);
                match next {
                    Some(next)
                        if after
                            .as_ref()
                            .is_none_or(|previous| next.membership_id > previous.membership_id) =>
                    {
                        after = Some(next);
                    }
                    Some(_) => {
                        return Err(CentralCommandError::InvalidInput(
                            "Central returned a member cursor that did not move forward",
                        ));
                    }
                    None => break,
                }
            }
            other => return write_outcome(other, false, stdout),
        }
    }
    write_members(&members, stdout)?;
    Ok(WorkspaceMembershipExit::Done)
}

fn write_members(
    members: &[WorkspaceMemberRecord],
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    if members.is_empty() {
        writeln!(stdout, "No members.")?;
        return Ok(());
    }
    for (index, member) in members.iter().enumerate() {
        if index > 0 {
            writeln!(stdout)?;
        }
        write_member(member, stdout)?;
    }
    Ok(())
}

fn write_member(
    member: &WorkspaceMemberRecord,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(stdout, "Person ID: {}", member.person_id)?;
    writeln!(stdout, "Role: {}", role_label(member.role))?;
    writeln!(stdout, "State: {}", state_label(member.state))?;
    writeln!(stdout, "Membership ID: {}", member.membership_id)?;
    Ok(())
}

fn write_human_reply(
    reply: &WorkspaceMembershipReply,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    match reply {
        WorkspaceMembershipReply::Member { membership } => {
            writeln!(stdout, "Workspace ID: {}", membership.workspace_id)?;
            write_member(membership, stdout)?;
        }
        WorkspaceMembershipReply::Removed {
            workspace_id,
            person_id,
        } => writeln!(
            stdout,
            "Removed person {person_id} from workspace {workspace_id}."
        )?,
        WorkspaceMembershipReply::Left {
            workspace_id,
            person_id,
        } => writeln!(stdout, "Person {person_id} left workspace {workspace_id}.")?,
        WorkspaceMembershipReply::MembersPage { members, .. } => write_members(members, stdout)?,
        WorkspaceMembershipReply::Refused { reason } => writeln!(
            stdout,
            "Central refused the membership operation: {}.",
            refusal_text(reason)
        )?,
    }
    Ok(())
}

const fn role_label(role: WorkspaceRole) -> &'static str {
    match role {
        WorkspaceRole::WorkspaceManager => "manager",
        WorkspaceRole::WorkspaceOperator => "operator",
        WorkspaceRole::WorkspaceMember => "member",
    }
}

const fn state_label(state: MembershipState) -> &'static str {
    match state {
        MembershipState::Active => "active",
        MembershipState::Removed => "removed",
    }
}

fn refusal_text(reason: &WorkspaceMembershipRefusal) -> String {
    match reason {
        WorkspaceMembershipRefusal::NotPermitted {} => "not permitted".to_owned(),
        WorkspaceMembershipRefusal::SecondFactorRequired { within_seconds } => {
            format!("recent second-factor sign-in required (within {within_seconds} seconds)")
        }
        WorkspaceMembershipRefusal::WorkspaceNotFound {} => "no such workspace".to_owned(),
        WorkspaceMembershipRefusal::WorkspaceArchived {} => "the workspace is archived".to_owned(),
        WorkspaceMembershipRefusal::NotMember {} => {
            "you are not a member of this workspace".to_owned()
        }
        WorkspaceMembershipRefusal::NotWorkspaceManager {} => {
            "only a workspace manager may do this".to_owned()
        }
        WorkspaceMembershipRefusal::LastWorkspaceManager {} => {
            "the workspace would have no active manager".to_owned()
        }
        WorkspaceMembershipRefusal::TargetPersonInactive {} => {
            "that person is not active in the organization".to_owned()
        }
        WorkspaceMembershipRefusal::TargetNotMember {} => {
            "that person is not a member of this workspace".to_owned()
        }
        WorkspaceMembershipRefusal::AlreadyMember {} => {
            "that person is already a member".to_owned()
        }
        WorkspaceMembershipRefusal::InvalidCursor {} => "the list cursor is invalid".to_owned(),
        WorkspaceMembershipRefusal::OperationConflict {} => {
            "operation ID conflicts with a previous request".to_owned()
        }
    }
}

#[cfg(test)]
#[path = "workspace_members_test.rs"]
mod tests;
