use std::{io::Write, os::unix::ffi::OsStrExt, path::Path};

use central_person_link_client::{
    PersonLinkClient,
    approvals::{
        ApprovalDecideReply, ApprovalDecisionOutcome, ApprovalInvalidReason, ApprovalListReply,
        ApprovalReadReply, ApprovalSummaryEnding, ApprovalSummaryState, AttachmentKind, DecidedBy,
        InvalidAnswer, LinkCallRefusal, OfferedOption, OptionEffect, OptionLifetime,
        OwnerDecisionOutcome, OwnerDecisionReply, OwnerDecisionRequest, RequestId, RequestKind,
        RequestSummary, RequestView, RetainedOptionStorage, ToolInput, ToolKind,
        TransientOptionStorage,
    },
};
use router_clock::RuntimeClock;
use serde::Serialize;
use uuid::{NoContext, Timestamp, Uuid};

use super::{
    CentralCommandError,
    arguments::{ApprovalAnswerChoice, ApprovalCommand, ApprovalDecisionArguments},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ApprovalExit {
    #[error("Central approval command completed")]
    Success,
    #[error("Central approval was already decided")]
    AlreadyDecided,
    #[error("Central approval ended before this answer")]
    TooLate,
    #[error("Central rejected the approval answer")]
    Invalid,
    #[error("Central approval is not visible")]
    NotVisible,
    #[error("Central approval operation conflicts with a saved operation")]
    OperationConflict,
    #[error("Central approval outcome is unknown")]
    Unknown,
    #[error("Central refused the approval request")]
    Refused,
}

impl ApprovalExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Success => 0,
            Self::AlreadyDecided => 3,
            Self::TooLate => 4,
            Self::Invalid => 5,
            Self::NotVisible => 6,
            Self::OperationConflict => 7,
            Self::Unknown => 8,
            Self::Refused => 9,
        }
    }
}

pub(super) async fn run(
    command: ApprovalCommand,
    resolved_target: &Path,
    client: &mut PersonLinkClient,
    clock: &dyn RuntimeClock,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ApprovalExit, CentralCommandError> {
    let status = match command {
        ApprovalCommand::List {
            output,
            filter,
            session_id,
        } => {
            let reply = client.list_session_approvals(filter, session_id).await?;
            if output.json {
                write_json(stdout, &reply)?;
            } else {
                let ApprovalListReply::Page { items, .. } = reply;
                if items.is_empty() {
                    writeln!(stdout, "No approval requests.")?;
                }
                for item in &items {
                    write_summary(stdout, &RequestSummary::from(item))?;
                }
            }
            ApprovalExit::Success
        }
        ApprovalCommand::Read { output, request_id } => {
            let reply = client.read_approval(request_id).await?;
            if output.json {
                write_json(stdout, &reply)?;
            } else {
                match &reply {
                    ApprovalReadReply::Request { view } => write_request(stdout, view)?,
                    ApprovalReadReply::NotVisible {} => {
                        writeln!(stdout, "Request is not visible.")?
                    }
                }
            }
            ApprovalExit::Success
        }
        ApprovalCommand::Decide(arguments) => {
            decide(arguments, resolved_target, client, clock, stdout, stderr).await?
        }
        ApprovalCommand::OwnerDecision { output, request } => {
            owner_decision(request, output.json, client, stdout, stderr).await?
        }
    };
    stdout.flush()?;
    Ok(status)
}

async fn owner_decision(
    request: OwnerDecisionRequest,
    json: bool,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ApprovalExit, CentralCommandError> {
    match client.owner_decision(request).await? {
        OwnerDecisionOutcome::Reply(reply) => {
            if json {
                write_json(stdout, &reply)?;
            }
            Ok(match reply {
                OwnerDecisionReply::Pending { proposal } => {
                    if !json {
                        writeln!(stdout, "Pending owner decision {}", proposal.entry_id)?;
                        writeln!(
                            stdout,
                            "Workspace {} · Project {}",
                            proposal.workspace_id, proposal.draft.project_id
                        )?;
                        writeln!(stdout, "{}", proposal.draft.body.as_str())?;
                        if !proposal.draft.tags.is_empty() {
                            let tags = proposal
                                .draft
                                .tags
                                .iter()
                                .map(|tag| tag.as_str())
                                .collect::<Vec<_>>();
                            writeln!(stdout, "Tags {}", tags.join(", "))?;
                        }
                        if let Some(supersedes) = proposal.draft.supersedes {
                            writeln!(stdout, "Supersedes {supersedes}")?;
                        }
                        if let Some(deliverable) = proposal.draft.deliverable_id {
                            writeln!(stdout, "Deliverable {deliverable}")?;
                        }
                    }
                    ApprovalExit::Success
                }
                OwnerDecisionReply::Recorded { entry_id } => {
                    if !json {
                        writeln!(stdout, "Recorded owner decision {entry_id}.")?;
                    }
                    ApprovalExit::Success
                }
                OwnerDecisionReply::NotFound {} => ApprovalExit::NotVisible,
                OwnerDecisionReply::Conflict {} => ApprovalExit::OperationConflict,
                OwnerDecisionReply::Refused { reason } => {
                    if !json {
                        writeln!(stderr, "Owner decision refused ({reason:?}).")?;
                    }
                    ApprovalExit::Invalid
                }
            })
        }
        OwnerDecisionOutcome::Refused { reason } => {
            writeln!(
                stderr,
                "Person link refused the owner decision ({reason:?})."
            )?;
            Ok(ApprovalExit::Refused)
        }
        OwnerDecisionOutcome::Unknown { entry_id, cause } => {
            writeln!(
                stderr,
                "Outcome unknown ({cause}). Retry record-owner-decision with the same entry ID {entry_id}."
            )?;
            Ok(ApprovalExit::Unknown)
        }
    }
}

async fn decide(
    arguments: ApprovalDecisionArguments,
    resolved_target: &Path,
    client: &mut PersonLinkClient,
    clock: &dyn RuntimeClock,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<ApprovalExit, CentralCommandError> {
    let operation_id = match arguments.operation_id.clone() {
        Some(id) => id,
        None => mint_operation_id(clock).map_err(CentralCommandError::before_decide)?,
    };
    writeln!(stderr, "Operation ID {operation_id}")
        .and_then(|()| stderr.flush())
        .map_err(|error| CentralCommandError::before_decide(error.into()))?;

    let reply = client
        .decide_approval(
            arguments.request_id.clone(),
            operation_id,
            arguments.answer(),
        )
        .await?;
    match reply {
        ApprovalDecisionOutcome::Reply(reply) => {
            if arguments.output.json {
                write_json(stdout, &reply)?;
            } else {
                writeln!(stdout, "{}", decision_text(&reply))?;
            }
            Ok(decision_status(&reply))
        }
        ApprovalDecisionOutcome::Refused { reason } => {
            if arguments.output.json {
                write_json(stdout, &DecisionReport::Refused { reason })?;
            } else {
                let reason = refusal_text(reason);
                writeln!(
                    stdout,
                    "Central refused the request: {reason}. The decision was not applied."
                )?;
            }
            Ok(ApprovalExit::Refused)
        }
        ApprovalDecisionOutcome::Unknown {
            operation_id,
            cause,
        } => {
            let retry_command = retry_command(&arguments, resolved_target, &operation_id);
            if arguments.output.json {
                write_json(
                    stdout,
                    &DecisionReport::Unknown {
                        operation_id: &operation_id,
                        cause: &cause.to_string(),
                        retry_command: &retry_command,
                    },
                )?;
            } else {
                writeln!(
                    stdout,
                    "Outcome unknown for operation {operation_id}. Cause: {cause}."
                )?;
                writeln!(stdout, "Retry with the same operation ID and answer:")?;
                writeln!(stdout, "{retry_command}")?;
            }
            Ok(ApprovalExit::Unknown)
        }
    }
}

fn mint_operation_id(clock: &dyn RuntimeClock) -> Result<RequestId, CentralCommandError> {
    let milliseconds =
        u64::try_from(clock.now().unix_millis()).map_err(|_| CentralCommandError::OperationId)?;
    let nanos = u32::try_from(milliseconds % 1_000)
        .map_err(|_| CentralCommandError::OperationId)?
        * 1_000_000;
    Uuid::new_v7(Timestamp::from_unix(NoContext, milliseconds / 1_000, nanos))
        .to_string()
        .parse()
        .map_err(|_| CentralCommandError::OperationId)
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum DecisionReport<'a> {
    Refused {
        reason: LinkCallRefusal,
    },
    Unknown {
        operation_id: &'a RequestId,
        cause: &'a str,
        retry_command: &'a str,
    },
}

fn refusal_text(reason: LinkCallRefusal) -> String {
    match reason {
        LinkCallRefusal::UnknownCall => "unknown call".to_owned(),
        LinkCallRefusal::WrongTarget => "wrong target".to_owned(),
        LinkCallRefusal::NotPermitted => "not permitted".to_owned(),
        LinkCallRefusal::AuthorityLapsed { cause } => format!("authority lapsed ({cause:?})"),
        LinkCallRefusal::SessionProofNotAccepted => "session proof was not accepted".to_owned(),
        LinkCallRefusal::CentralFault => "the call was rolled back or declined".to_owned(),
    }
}

fn retry_command(
    arguments: &ApprovalDecisionArguments,
    resolved_target: &Path,
    operation_id: &RequestId,
) -> String {
    let target = quote_target(resolved_target);
    let choice = match &arguments.choice {
        ApprovalAnswerChoice::Option(id) => format!("--option {}", id.get()),
        ApprovalAnswerChoice::QuestionJson { raw, .. } => {
            format!("--question-json {}", crate::token::quote_posix(raw))
        }
        ApprovalAnswerChoice::DeclineQuestion => "--decline-question".to_owned(),
    };
    let json = if arguments.output.json { " --json" } else { "" };
    format!(
        "codex-router central approvals decide --target={target} {} {choice} --operation {operation_id}{json}",
        arguments.request_id
    )
}

fn quote_target(target: &Path) -> String {
    let name = target.as_os_str();
    if let Some(name) = name
        .to_str()
        .filter(|name| !name.chars().any(char::is_control))
    {
        return crate::token::quote_posix(name);
    }
    let escaped: String = name
        .as_bytes()
        .iter()
        .map(|byte| format!("\\{byte:03o}"))
        .collect();
    format!("$'{escaped}'")
}

fn decision_status(reply: &ApprovalDecideReply) -> ApprovalExit {
    match reply {
        ApprovalDecideReply::SavedDecision { .. } => ApprovalExit::Success,
        ApprovalDecideReply::AlreadyDecided { .. } => ApprovalExit::AlreadyDecided,
        ApprovalDecideReply::TooLate {} => ApprovalExit::TooLate,
        ApprovalDecideReply::Invalid { .. } => ApprovalExit::Invalid,
        ApprovalDecideReply::NotVisible {} => ApprovalExit::NotVisible,
        ApprovalDecideReply::OperationConflict {} => ApprovalExit::OperationConflict,
    }
}

fn decision_text(reply: &ApprovalDecideReply) -> String {
    match reply {
        ApprovalDecideReply::SavedDecision { .. } => "Decision saved.".to_owned(),
        ApprovalDecideReply::AlreadyDecided { by, at } => {
            let actor = match by {
                DecidedBy::Person { person_id } => format!("person {person_id}"),
                DecidedBy::ApprovalLease {
                    approval_grant_lease_id,
                    issuer_person_id,
                    ..
                } => format!(
                    "approval lease {approval_grant_lease_id} granted by {issuer_person_id}"
                ),
                DecidedBy::Session { session } => format!("session {session}"),
            };
            format!("Already decided by {actor} at {}.", at.to_rfc3339())
        }
        ApprovalDecideReply::TooLate {} => "Too late. The request has ended.".to_owned(),
        ApprovalDecideReply::Invalid { reason } => {
            format!("Invalid answer. {}", invalid_reason(reason))
        }
        ApprovalDecideReply::NotVisible {} => "Request is not visible.".to_owned(),
        ApprovalDecideReply::OperationConflict {} => {
            "Operation ID is already bound to a different request or answer.".to_owned()
        }
    }
}

fn invalid_reason(reason: &ApprovalInvalidReason) -> String {
    match reason {
        ApprovalInvalidReason::InvalidAnswer {
            reason: InvalidAnswer::WrongKind {},
        } => "The answer does not match the request kind.".to_owned(),
        ApprovalInvalidReason::InvalidAnswer {
            reason: InvalidAnswer::UnofferedOption { option_id },
        } => format!("Option {} was not offered.", option_id.get()),
        ApprovalInvalidReason::InvalidAnswer { reason } => format!("{reason:?}"),
        ApprovalInvalidReason::InvalidApprovalEnding { reason } => reason.to_string(),
    }
}

fn write_json(stdout: &mut impl Write, reply: &impl Serialize) -> Result<(), CentralCommandError> {
    serde_json::to_writer(&mut *stdout, reply)?;
    writeln!(stdout)?;
    Ok(())
}

fn write_summary(stdout: &mut impl Write, summary: &RequestSummary) -> std::io::Result<()> {
    let kind = match summary.kind {
        RequestKind::ProviderApproval => "provider approval",
        RequestKind::ProviderQuestion => "provider question",
    };
    let state = match summary.state {
        ApprovalSummaryState::Waiting {} => "waiting",
        ApprovalSummaryState::Ended {
            ending: ApprovalSummaryEnding::Decided,
        } => "decided",
        ApprovalSummaryState::Ended {
            ending: ApprovalSummaryEnding::Cancelled,
        } => "cancelled",
        ApprovalSummaryState::Ended {
            ending: ApprovalSummaryEnding::TimedOut,
        } => "timed out",
    };
    writeln!(
        stdout,
        "{}  {kind}  {state}  session {}",
        summary.request_id, summary.session_id
    )
}

fn write_request(stdout: &mut impl Write, view: &RequestView) -> std::io::Result<()> {
    write_summary(stdout, &RequestSummary::from(view))?;
    writeln!(stdout, "Deadline {}", view.window().deadline().to_rfc3339())?;
    if let Some(offer) = view.provider_approval_offer() {
        writeln!(stdout, "{}", offer.title().as_str().escape_debug())?;
        if let Some(description) = offer.description() {
            writeln!(stdout, "{}", description.as_str().escape_debug())?;
        }
        write_offered_options(stdout, offer.options().as_slice())?;
    }
    if let Some(offer) = view.provider_tool_request_offer() {
        writeln!(stdout, "{}", offer.title().escape_debug())?;
        let kind = tool_kind_text(offer.kind());
        if let Some(tool) = offer.tool() {
            writeln!(stdout, "Tool {} ({kind})", tool.escape_debug())?;
        } else {
            writeln!(stdout, "Kind {kind}")?;
        }
        match offer.input() {
            ToolInput::Reported { json } => {
                writeln!(stdout, "Input {}", escape_terminal_json(json))?;
            }
            ToolInput::NotReported {} => {
                writeln!(stdout, "The agent didn't say what the input is.")?;
            }
        }
        for change in offer.changes() {
            writeln!(stdout, "Change {}", change.path.escape_debug())?;
            if let Some(old_text) = &change.old_text {
                writeln!(stdout, "Old: {}", old_text.escape_debug())?;
            }
            writeln!(stdout, "New: {}", change.new_text.escape_debug())?;
        }
        for text in offer.texts() {
            writeln!(stdout, "Text {}", text.escape_debug())?;
        }
        for location in offer.locations() {
            match location.line {
                Some(line) => writeln!(stdout, "Location {}:{line}", location.path.escape_debug())?,
                None => writeln!(stdout, "Location {}", location.path.escape_debug())?,
            }
        }
        for attachment in offer.attachments() {
            let kind = attachment_kind_text(attachment.kind);
            match (&attachment.name, attachment.size) {
                (Some(name), Some(size)) => {
                    writeln!(
                        stdout,
                        "Attachment {kind} {} ({size} bytes)",
                        name.escape_debug()
                    )?;
                }
                (Some(name), None) => {
                    writeln!(stdout, "Attachment {kind} {}", name.escape_debug())?;
                }
                (None, Some(size)) => writeln!(stdout, "Attachment {kind} ({size} bytes)")?,
                (None, None) => writeln!(stdout, "Attachment {kind}")?,
            }
        }
        write_offered_options(stdout, offer.options().as_slice())?;
    }
    if let Some(offer) = view.provider_question_offer() {
        writeln!(stdout, "{}", offer.prompt().as_str().escape_debug())?;
        for field in offer.fields().as_slice() {
            write_question_field(stdout, field)?;
        }
    }
    Ok(())
}

#[path = "approvals/approval_questions.rs"]
mod approval_questions;
use approval_questions::write_question_field;

fn write_offered_options(
    stdout: &mut impl Write,
    options: &[OfferedOption],
) -> std::io::Result<()> {
    for option in options {
        let effect = match option.effect {
            OptionEffect::Allow => "allow",
            OptionEffect::Decline => "decline",
            OptionEffect::Abort => "abort",
        };
        let lifetime = option_lifetime_text(option.lasts);
        writeln!(
            stdout,
            "Option {}  {}  (effect {effect}, {lifetime})",
            option.id.get(),
            option.label.as_str().escape_debug()
        )?;
    }
    Ok(())
}

const fn tool_kind_text(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "switchMode",
        ToolKind::Other => "other",
    }
}

const fn attachment_kind_text(kind: AttachmentKind) -> &'static str {
    match kind {
        AttachmentKind::Image => "image",
        AttachmentKind::Audio => "audio",
        AttachmentKind::Resource => "resource",
        AttachmentKind::Terminal => "terminal",
    }
}

fn option_lifetime_text(lifetime: OptionLifetime) -> &'static str {
    match lifetime {
        OptionLifetime::ThisRequest {} => "this request, kept nowhere",
        OptionLifetime::ThisTurn {
            kept: TransientOptionStorage::Nowhere,
        } => "this turn, kept nowhere",
        OptionLifetime::ThisTurn {
            kept: TransientOptionStorage::AgentMemory,
        } => "this turn, kept in agent memory",
        OptionLifetime::ThisSession {
            kept: TransientOptionStorage::Nowhere,
        } => "this session, kept nowhere",
        OptionLifetime::ThisSession {
            kept: TransientOptionStorage::AgentMemory,
        } => "this session, kept in agent memory",
        OptionLifetime::KeptUntilChanged {
            kept: RetainedOptionStorage::AgentSettingsFile,
        } => "kept until changed in the agent's settings file",
        OptionLifetime::KeptUntilChanged {
            kept: RetainedOptionStorage::AgentRulesFile,
        } => "kept until changed in the agent's rules file",
        OptionLifetime::NotVerified {} => "lifetime and storage not verified",
    }
}

fn escape_terminal_json(json: &str) -> String {
    let mut escaped = String::with_capacity(json.len());
    for chunk in json.split_inclusive(['"', '\'', '\\']) {
        let mut chars = chunk.chars();
        match chars.next_back() {
            Some(delim @ ('"' | '\'' | '\\')) => {
                escaped.extend(chars.as_str().escape_debug());
                escaped.push(delim);
            }
            _ => escaped.extend(chunk.escape_debug()),
        }
    }
    escaped
}

#[cfg(test)]
#[path = "approvals_test.rs"]
mod tests;
