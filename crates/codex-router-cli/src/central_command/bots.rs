//! `codex-router central bot <register|revoke|get|list|start-session|end-session|list-sessions|raise-approval|list-approvals>`.
use std::io::Write;

use central_person_link_client::{
    PersonLinkClient,
    bots::{
        ApprovalRequestId, BotApprovalProvenanceView, BotHarnessSubmission, BotInternalSessionView,
        BotSessionId, CollaborationPageLimit, LinkCallRefusal, PostText, RequestId, ResourceName,
        SwitchboardBotAnswer, SwitchboardBotId, SwitchboardBotOperation, SwitchboardBotOutcome,
        SwitchboardBotRefusal, SwitchboardBotResult, SwitchboardBotState, SwitchboardBotView,
        WorkspaceId,
    },
};
use clap::{Args, Subcommand};
use router_clock::RuntimeClock;
use serde::Serialize;
use uuid::{NoContext, Timestamp, Uuid};

use super::{CentralCommandError, arguments::FleetTargetArguments};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BotExit {
    #[error("Central completed the Switchboard bot operation")]
    Done,
    #[error("Central refused the Switchboard bot operation")]
    Refused,
    #[error("Central reported a conflict while applying the Switchboard bot operation")]
    Conflict,
    #[error("Central is temporarily unavailable")]
    Unavailable,
    #[error("Central Switchboard bot outcome is unknown")]
    Unknown,
}

impl BotExit {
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
pub(crate) enum BotCommand {
    Register(RegisterBotArguments),
    Revoke(RevokeBotArguments),
    Get(GetBotArguments),
    List(ListBotsArguments),
    StartSession(StartBotSessionArguments),
    EndSession(EndBotSessionArguments),
    ListSessions(ListBotSessionsArguments),
    RaiseApproval(RaiseBotApprovalArguments),
    ListApprovals(ListBotApprovalsArguments),
}

impl BotCommand {
    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        match self {
            Self::Register(args) => &args.fleet,
            Self::Revoke(args) => &args.fleet,
            Self::Get(args) => &args.fleet,
            Self::List(args) => &args.fleet,
            Self::StartSession(args) => &args.fleet,
            Self::EndSession(args) => &args.fleet,
            Self::ListSessions(args) => &args.fleet,
            Self::RaiseApproval(args) => &args.fleet,
            Self::ListApprovals(args) => &args.fleet,
        }
    }

    fn json(&self) -> bool {
        match self {
            Self::Register(args) => args.json,
            Self::Revoke(args) => args.json,
            Self::Get(args) => args.json,
            Self::List(args) => args.json,
            Self::StartSession(args) => args.json,
            Self::EndSession(args) => args.json,
            Self::ListSessions(args) => args.json,
            Self::RaiseApproval(args) => args.json,
            Self::ListApprovals(args) => args.json,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum BotAction {
    /// Register a single-home Switchboard bot (`pi_durable` or `oss_harness`).
    Register(RegisterBotArguments),
    /// Revoke a registered Switchboard bot.
    Revoke(RevokeBotArguments),
    /// Inspect one registered Switchboard bot.
    Get(GetBotArguments),
    /// List registered Switchboard bots.
    List(ListBotsArguments),
    /// Start an isolated internal session for an active Switchboard bot.
    StartSession(StartBotSessionArguments),
    /// End an owned active internal session for a Switchboard bot.
    EndSession(EndBotSessionArguments),
    /// List internal sessions for a Switchboard bot.
    ListSessions(ListBotSessionsArguments),
    /// Raise a workspace-anchored runtime approval request for an active Switchboard bot.
    RaiseApproval(RaiseBotApprovalArguments),
    /// List runtime approval requests raised by Switchboard bots.
    ListApprovals(ListBotApprovalsArguments),
}

impl BotAction {
    pub(super) fn into_command(self) -> BotCommand {
        match self {
            Self::Register(args) => BotCommand::Register(args),
            Self::Revoke(args) => BotCommand::Revoke(args),
            Self::Get(args) => BotCommand::Get(args),
            Self::List(args) => BotCommand::List(args),
            Self::StartSession(args) => BotCommand::StartSession(args),
            Self::EndSession(args) => BotCommand::EndSession(args),
            Self::ListSessions(args) => BotCommand::ListSessions(args),
            Self::RaiseApproval(args) => BotCommand::RaiseApproval(args),
            Self::ListApprovals(args) => BotCommand::ListApprovals(args),
        }
    }
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct RegisterBotArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    /// Home workspace ID (repeatable so Central enforces single-home membership explicitly).
    #[arg(long = "workspace-id", value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_ids: Vec<WorkspaceId>,
    #[arg(long, value_name = "NAME", value_parser = parse_resource_name)]
    pub name: ResourceName,
    #[arg(long, value_name = "HARNESS", value_parser = parse_harness_submission)]
    pub harness: BotHarnessSubmission,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct RevokeBotArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct GetBotArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListBotsArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: Option<WorkspaceId>,
    #[arg(long, value_name = "STATE", value_parser = parse_bot_state)]
    pub state: Option<SwitchboardBotState>,
    #[arg(long, value_name = "LIMIT", value_parser = parse_page_limit, default_value = "50")]
    pub limit: CollaborationPageLimit,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub after: Option<SwitchboardBotId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct StartBotSessionArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct EndBotSessionArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long, value_name = "BOT_SESSION_ID", value_parser = parse_bot_session_id)]
    pub bot_session_id: BotSessionId,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListBotSessionsArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long, value_name = "LIMIT", value_parser = parse_page_limit, default_value = "50")]
    pub limit: CollaborationPageLimit,
    #[arg(long, value_name = "BOT_SESSION_ID", value_parser = parse_bot_session_id)]
    pub after: Option<BotSessionId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct RaiseBotApprovalArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: SwitchboardBotId,
    #[arg(long, value_name = "BOT_SESSION_ID", value_parser = parse_bot_session_id)]
    pub bot_session_id: Option<BotSessionId>,
    #[arg(long, value_name = "SUMMARY", value_parser = parse_post_text)]
    pub summary: PostText,
    #[arg(long, value_name = "REQUEST_ID", value_parser = parse_request_id)]
    pub request_id: Option<RequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct ListBotApprovalsArguments {
    #[command(flatten)]
    pub fleet: FleetTargetArguments,
    #[arg(long, value_name = "BOT_ID", value_parser = parse_bot_id)]
    pub bot_id: Option<SwitchboardBotId>,
    #[arg(long, value_name = "WORKSPACE_ID", value_parser = parse_workspace_id)]
    pub workspace_id: Option<WorkspaceId>,
    #[arg(long, value_name = "LIMIT", value_parser = parse_page_limit, default_value = "50")]
    pub limit: CollaborationPageLimit,
    #[arg(long, value_name = "APPROVAL_REQUEST_ID", value_parser = parse_approval_request_id)]
    pub after: Option<ApprovalRequestId>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum BotOutcomeReport<'a> {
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

pub(super) async fn run(
    command: BotCommand,
    client: &mut PersonLinkClient,
    clock: &dyn RuntimeClock,
    stdout: &mut impl Write,
) -> Result<BotExit, CentralCommandError> {
    let json_output = command.json();
    let operation = build_operation(command, clock)?;
    let mutation_request_id = operation.mutation_request_id().cloned();
    let outcome = client.switchboard_bot(operation).await?;
    let status = match outcome {
        SwitchboardBotOutcome::Reply(SwitchboardBotResult::OutcomeUnknown {}) => {
            if let Some(request_id) = mutation_request_id.as_ref() {
                if json_output {
                    serde_json::to_writer(
                        &mut *stdout,
                        &BotOutcomeReport::OutcomeUnknown { request_id },
                    )?;
                    writeln!(stdout)?;
                } else {
                    writeln!(stdout, "Outcome unknown for request {request_id}.")?;
                    writeln!(
                        stdout,
                        "Retry within 24 hours with the same request ID: --request-id {request_id}"
                    )?;
                }
            } else if json_output {
                serde_json::to_writer(&mut *stdout, &SwitchboardBotResult::OutcomeUnknown {})?;
                writeln!(stdout)?;
            } else {
                writeln!(stdout, "Outcome unknown; retry the command.")?;
            }
            BotExit::Unknown
        }
        SwitchboardBotOutcome::Reply(result) => {
            if json_output {
                serde_json::to_writer(&mut *stdout, &result)?;
                writeln!(stdout)?;
            } else {
                render_result(&result, stdout)?;
            }
            exit_for_result(&result)
        }
        SwitchboardBotOutcome::Refused { reason } => {
            if json_output {
                serde_json::to_writer(&mut *stdout, &BotOutcomeReport::LinkRefused { reason })?;
                writeln!(stdout)?;
            } else {
                writeln!(stdout, "Refused at person link: {reason:?}")?;
            }
            BotExit::Refused
        }
        SwitchboardBotOutcome::PossiblyApplied { request_id, cause } => {
            let cause_text = cause.to_string();
            if json_output {
                serde_json::to_writer(
                    &mut *stdout,
                    &BotOutcomeReport::PossiblyApplied {
                        request_id: &request_id,
                        cause: &cause_text,
                    },
                )?;
                writeln!(stdout)?;
            } else {
                writeln!(
                    stdout,
                    "Outcome unknown (possibly applied) for request {request_id}: {cause_text}"
                )?;
                writeln!(
                    stdout,
                    "Retry within 24 hours with the same request ID: --request-id {request_id}"
                )?;
            }
            BotExit::Unknown
        }
    };
    stdout.flush()?;
    Ok(status)
}

fn build_operation(
    command: BotCommand,
    clock: &dyn RuntimeClock,
) -> Result<SwitchboardBotOperation, CentralCommandError> {
    Ok(match command {
        BotCommand::Register(args) => SwitchboardBotOperation::RegisterBot {
            request_id: resolve_request_id(args.request_id, clock)?,
            home_workspaces: args.workspace_ids,
            display_name: args.name,
            harness_kind: args.harness,
        },
        BotCommand::Revoke(args) => SwitchboardBotOperation::RevokeBot {
            request_id: resolve_request_id(args.request_id, clock)?,
            bot_id: args.bot_id,
        },
        BotCommand::Get(args) => SwitchboardBotOperation::GetBot {
            bot_id: args.bot_id,
        },
        BotCommand::List(args) => SwitchboardBotOperation::ListBots {
            workspace_id: args.workspace_id,
            state: args.state,
            limit: args.limit,
            after_bot_id: args.after,
        },
        BotCommand::StartSession(args) => SwitchboardBotOperation::StartInternalSession {
            request_id: resolve_request_id(args.request_id, clock)?,
            bot_id: args.bot_id,
        },
        BotCommand::EndSession(args) => SwitchboardBotOperation::EndInternalSession {
            request_id: resolve_request_id(args.request_id, clock)?,
            bot_id: args.bot_id,
            bot_session_id: args.bot_session_id,
        },
        BotCommand::ListSessions(args) => SwitchboardBotOperation::ListInternalSessions {
            bot_id: args.bot_id,
            limit: args.limit,
            after_bot_session_id: args.after,
        },
        BotCommand::RaiseApproval(args) => SwitchboardBotOperation::RaiseBotApproval {
            request_id: resolve_request_id(args.request_id, clock)?,
            bot_id: args.bot_id,
            bot_session_id: args.bot_session_id,
            summary: args.summary,
        },
        BotCommand::ListApprovals(args) => SwitchboardBotOperation::ListBotApprovals {
            bot_id: args.bot_id,
            workspace_id: args.workspace_id,
            limit: args.limit,
            after_approval_request_id: args.after,
        },
    })
}

fn resolve_request_id(
    supplied: Option<RequestId>,
    clock: &dyn RuntimeClock,
) -> Result<RequestId, CentralCommandError> {
    if let Some(id) = supplied {
        return Ok(id);
    }
    let millis = u64::try_from(clock.now().unix_millis()).unwrap_or_default();
    let nanos = u32::try_from(millis % 1_000).unwrap_or_default() * 1_000_000;
    let uuid = Uuid::new_v7(Timestamp::from_unix(NoContext, millis / 1_000, nanos));
    RequestId::try_from(uuid.to_string()).map_err(|_| CentralCommandError::OperationId)
}

fn exit_for_result(result: &SwitchboardBotResult) -> BotExit {
    match result {
        SwitchboardBotResult::Done { .. } => BotExit::Done,
        SwitchboardBotResult::Refused { .. } => BotExit::Refused,
        SwitchboardBotResult::Conflict {} => BotExit::Conflict,
        SwitchboardBotResult::CentralUnavailable {} => BotExit::Unavailable,
        SwitchboardBotResult::OutcomeUnknown {} => BotExit::Unknown,
    }
}

fn render_result(
    result: &SwitchboardBotResult,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    match result {
        SwitchboardBotResult::Done { answer } => render_answer(answer, stdout),
        SwitchboardBotResult::Refused { refusal } => {
            writeln!(stdout, "Refused: {}", describe_refusal(refusal))?;
            Ok(())
        }
        SwitchboardBotResult::Conflict {} => {
            writeln!(stdout, "Conflict while applying Switchboard bot mutation.")?;
            Ok(())
        }
        SwitchboardBotResult::CentralUnavailable {} => {
            writeln!(stdout, "Central is temporarily unavailable.")?;
            Ok(())
        }
        SwitchboardBotResult::OutcomeUnknown {} => {
            writeln!(stdout, "Outcome unknown; retry with --request-id.")?;
            Ok(())
        }
    }
}

fn render_answer(
    answer: &SwitchboardBotAnswer,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    match answer {
        SwitchboardBotAnswer::Registered { request_id, bot } => {
            writeln!(stdout, "Registered Switchboard bot (request {request_id}):")?;
            render_bot_line(bot, stdout)
        }
        SwitchboardBotAnswer::Revoked { request_id, bot } => {
            writeln!(stdout, "Revoked Switchboard bot (request {request_id}):")?;
            render_bot_line(bot, stdout)
        }
        SwitchboardBotAnswer::Bot { bot } => render_bot_line(bot, stdout),
        SwitchboardBotAnswer::BotsListed {
            bots,
            next_after_bot_id,
            ..
        } => {
            if bots.is_empty() {
                writeln!(stdout, "No Switchboard bots.")?;
            } else {
                for bot in bots {
                    render_bot_line(bot, stdout)?;
                }
            }
            if let Some(next) = next_after_bot_id {
                writeln!(stdout, "next_after: {next}")?;
            }
            Ok(())
        }
        SwitchboardBotAnswer::InternalSessionStarted {
            request_id,
            session,
        } => {
            writeln!(
                stdout,
                "Started bot internal session (request {request_id}):"
            )?;
            render_session_line(session, stdout)
        }
        SwitchboardBotAnswer::InternalSessionEnded {
            request_id,
            session,
        } => {
            writeln!(stdout, "Ended bot internal session (request {request_id}):")?;
            render_session_line(session, stdout)
        }
        SwitchboardBotAnswer::InternalSessionsListed {
            sessions,
            next_after_bot_session_id,
            ..
        } => {
            if sessions.is_empty() {
                writeln!(stdout, "No internal bot sessions.")?;
            } else {
                for session in sessions {
                    render_session_line(session, stdout)?;
                }
            }
            if let Some(next) = next_after_bot_session_id {
                writeln!(stdout, "next_after: {next}")?;
            }
            Ok(())
        }
        SwitchboardBotAnswer::ApprovalRaised {
            request_id,
            approval,
        } => {
            writeln!(stdout, "Raised bot approval (request {request_id}):")?;
            render_approval_line(approval, stdout)
        }
        SwitchboardBotAnswer::ApprovalsListed {
            approvals,
            next_after_approval_request_id,
            ..
        } => {
            if approvals.is_empty() {
                writeln!(stdout, "No Switchboard bot approvals.")?;
            } else {
                for approval in approvals {
                    render_approval_line(approval, stdout)?;
                }
            }
            if let Some(next) = next_after_approval_request_id {
                writeln!(stdout, "next_after: {next}")?;
            }
            Ok(())
        }
    }
}

fn render_bot_line(
    bot: &SwitchboardBotView,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(
        stdout,
        "{}\t{}\t{}\t{}\t{}",
        bot.bot_id(),
        bot.state().as_str(),
        bot.harness_kind().as_str(),
        bot.workspace_id(),
        bot.display_name().as_str()
    )?;
    Ok(())
}

fn render_session_line(
    session: &BotInternalSessionView,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(
        stdout,
        "{}\t{}\t{}\t{}",
        session.bot_session_id(),
        session.state().as_str(),
        session.bot_id(),
        session.workspace_id()
    )?;
    Ok(())
}

fn render_approval_line(
    approval: &BotApprovalProvenanceView,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    writeln!(
        stdout,
        "{}\t{}\t{}\t{}\t{}",
        approval.approval_request_id(),
        approval.origin_kind().as_str(),
        approval.workspace_id(),
        approval.state().as_str(),
        approval.summary().as_str()
    )?;
    Ok(())
}

fn describe_refusal(refusal: &SwitchboardBotRefusal) -> String {
    match refusal {
        SwitchboardBotRefusal::PersonCallerRequired {} => {
            "a signed-in person caller is required".to_owned()
        }
        SwitchboardBotRefusal::ExternalWebhookBotNotAllowed {} => {
            "external webhook bots are not allowed; use pi_durable or oss_harness".to_owned()
        }
        SwitchboardBotRefusal::HomeWorkspaceRequired {} => {
            "exactly one home workspace is required (0 supplied)".to_owned()
        }
        SwitchboardBotRefusal::MultipleHomeWorkspacesNotAllowed { count } => {
            format!("exactly one home workspace is required ({count} supplied)")
        }
        SwitchboardBotRefusal::WorkspaceNotFound { workspace_id } => {
            format!("workspace {workspace_id} was not found")
        }
        SwitchboardBotRefusal::BotNotFound { bot_id } => {
            format!("Switchboard bot {bot_id} was not found")
        }
        SwitchboardBotRefusal::BotNotActive { bot_id, state } => {
            format!(
                "Switchboard bot {bot_id} is not active ({})",
                state.as_str()
            )
        }
        SwitchboardBotRefusal::BotAlreadyRevoked { bot_id } => {
            format!("Switchboard bot {bot_id} is already revoked")
        }
        SwitchboardBotRefusal::BotSessionNotFound { bot_session_id } => {
            format!("bot internal session {bot_session_id} was not found")
        }
        SwitchboardBotRefusal::BotSessionNotOwnedByBot {
            bot_id,
            bot_session_id,
        } => {
            format!("bot internal session {bot_session_id} is not owned by bot {bot_id}")
        }
        SwitchboardBotRefusal::BotSessionAlreadyEnded { bot_session_id } => {
            format!("bot internal session {bot_session_id} is already ended")
        }
        SwitchboardBotRefusal::BotSessionNotActive {
            bot_session_id,
            state,
        } => {
            format!(
                "bot internal session {bot_session_id} is not active ({})",
                state.as_str()
            )
        }
        SwitchboardBotRefusal::RequestIdReused {} => {
            "request ID was already used for a different operation".to_owned()
        }
    }
}

fn parse_workspace_id(value: &str) -> Result<WorkspaceId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 workspace ID".to_owned())
}

fn parse_bot_id(value: &str) -> Result<SwitchboardBotId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 Switchboard bot ID".to_owned())
}

fn parse_bot_session_id(value: &str) -> Result<BotSessionId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 bot session ID".to_owned())
}

fn parse_approval_request_id(value: &str) -> Result<ApprovalRequestId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 approval request ID".to_owned())
}

fn parse_request_id(value: &str) -> Result<RequestId, String> {
    value
        .parse()
        .map_err(|_| "use a UUIDv7 request ID".to_owned())
}

fn parse_resource_name(value: &str) -> Result<ResourceName, String> {
    ResourceName::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_post_text(value: &str) -> Result<PostText, String> {
    PostText::try_from(value.to_owned()).map_err(|error| error.to_string())
}

fn parse_harness_submission(value: &str) -> Result<BotHarnessSubmission, String> {
    BotHarnessSubmission::from_wire(value)
        .ok_or_else(|| "use pi_durable, oss_harness or external_webhook".to_owned())
}

fn parse_bot_state(value: &str) -> Result<SwitchboardBotState, String> {
    SwitchboardBotState::from_stored(value).ok_or_else(|| "use active or revoked".to_owned())
}

fn parse_page_limit(value: &str) -> Result<CollaborationPageLimit, String> {
    let raw: u16 = value
        .parse()
        .map_err(|_| "use an integer page limit between 1 and 100".to_owned())?;
    CollaborationPageLimit::new(raw).map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "bots_test.rs"]
mod tests;
