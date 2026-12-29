//! Inspect the organization's engine or recover a retired attempt.
use super::{CentralCommandError, arguments::FleetTargetArguments};
use central_person_link_client::{
    PersonLinkClient, PersonLinkError,
    engine::{
        OrganizationEngineRepairRefusal as Refusal, OrganizationEngineRepairReply as Reply,
        PersonEngineRetiredPageLimit, RequestId,
    },
};
use clap::{Args, Subcommand};
use std::io::Write;
use uuid::Uuid;

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct EngineOutput {
    #[command(flatten)]
    fleet: FleetTargetArguments,
    /// Print the result as one JSON document.
    #[arg(long)]
    json: bool,
}

#[derive(Args, Clone, Debug, Eq, PartialEq)]
pub(crate) struct RepairArguments {
    #[command(flatten)]
    output: EngineOutput,
    #[arg(value_parser = parse_attempt)]
    attempt_id: Uuid,
    /// Reuse the original operation ID to reconcile an unknown outcome.
    #[arg(long, value_name = "UUIDV7")]
    operation_id: Option<RequestId>,
}

#[derive(Subcommand, Clone, Debug, Eq, PartialEq)]
pub(crate) enum EngineCommand {
    /// Show failure counts and the published alarm.
    Health(EngineOutput),
    /// List one page of retired attempts in attempt ID order.
    Retired {
        #[command(flatten)]
        output: EngineOutput,
        /// Continue after the cursor from the previous page.
        #[arg(long, value_parser = parse_attempt)]
        after: Option<Uuid>,
        #[arg(long, value_parser = parse_limit, default_value = "100", value_name = "1..=100")]
        limit: PersonEngineRetiredPageLimit,
    },
    /// Let the engine try the retired work again.
    Retry(RepairArguments),
    /// Finish a supported retired subject without retrying it.
    Discard(RepairArguments),
}

fn parse_limit(value: &str) -> Result<PersonEngineRetiredPageLimit, String> {
    value
        .parse::<u16>()
        .ok()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| "use a limit from 1 to 100".to_owned())
}

fn parse_attempt(value: &str) -> Result<Uuid, String> {
    value
        .parse::<Uuid>()
        .ok()
        .filter(|id| {
            id.get_version_num() == 7
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == value
        })
        .ok_or_else(|| "use a canonical UUIDv7 attempt ID".to_owned())
}

impl EngineCommand {
    fn output(&self) -> &EngineOutput {
        match self {
            Self::Health(output) | Self::Retired { output, .. } => output,
            Self::Retry(args) | Self::Discard(args) => &args.output,
        }
    }
    pub(super) fn fleet(&self) -> &FleetTargetArguments {
        &self.output().fleet
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EngineRepairExit {
    #[error("Engine call succeeded")]
    Success,
    #[error("Engine call refused")]
    Refused,
    #[error("Engine repair outcome is unknown")]
    Unknown,
}

impl EngineRepairExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Success => 0,
            Self::Refused => 3,
            Self::Unknown => 8,
        }
    }
}

pub(super) async fn run(
    command: EngineCommand,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<EngineRepairExit, CentralCommandError> {
    let json = command.output().json;
    let (action, answer) = match command {
        EngineCommand::Health(_) => (None, client.engine_health().await),
        EngineCommand::Retired { after, limit, .. } => {
            (None, client.engine_retired(after, limit).await)
        }
        EngineCommand::Retry(args) => (
            Some(("retry", args.attempt_id)),
            client
                .engine_retry(args.attempt_id, args.operation_id)
                .await,
        ),
        EngineCommand::Discard(args) => (
            Some(("discard", args.attempt_id)),
            client
                .engine_discard(args.attempt_id, args.operation_id)
                .await,
        ),
    };
    write_answer(json, action, answer, stdout)
}

fn write_answer(
    json: bool,
    action: Option<(&str, Uuid)>,
    answer: Result<Reply, PersonLinkError>,
    stdout: &mut impl Write,
) -> Result<EngineRepairExit, CentralCommandError> {
    let status = match answer {
        Err(PersonLinkError::EngineRepairAnswerLost { operation_id }) => {
            let (verb, attempt) = action.ok_or(PersonLinkError::Protocol)?;
            if json {
                writeln!(
                    stdout,
                    "{}",
                    serde_json::json!({"error":"answerLost","operationId":operation_id})
                )?;
            } else {
                writeln!(
                    stdout,
                    "Engine repair outcome is unknown; retry safely with: codex-router central engine {verb} {attempt} --operation-id {operation_id}"
                )?;
            }
            EngineRepairExit::Unknown
        }
        Err(error) => return Err(error.into()),
        Ok(reply) => {
            let status = if matches!(reply, Reply::Refused { .. }) {
                EngineRepairExit::Refused
            } else {
                EngineRepairExit::Success
            };
            if json {
                serde_json::to_writer(&mut *stdout, &reply)?;
                writeln!(stdout)?;
            } else {
                write_text(reply, stdout)?;
            }
            status
        }
    };
    stdout.flush()?;
    Ok(status)
}

fn write_text(reply: Reply, stdout: &mut impl Write) -> std::io::Result<()> {
    match reply {
        Reply::Health {
            kinds,
            alarm_at_millis,
            alarm_missing,
            has_retired_wake_deliveries,
        } => {
            if has_retired_wake_deliveries {
                writeln!(
                    stdout,
                    "Some wake deliveries were skipped after their retry."
                )?;
            }
            match alarm_at_millis {
                Some(at) => writeln!(stdout, "Alarm at {} ms since Unix epoch.", at.0)?,
                None if alarm_missing => writeln!(stdout, "Alarm missing for pending work.")?,
                None => writeln!(stdout, "No alarm scheduled.")?,
            }
            for entry in kinds {
                write!(
                    stdout,
                    "{:?}: {} failing, {} retired",
                    entry.kind, entry.failing, entry.retired
                )?;
                if let Some(at) = entry.oldest_first_failed_at_millis {
                    write!(stdout, ", oldest failure at {} ms", at.0)?;
                }
                if let Some(class) = entry.last_failure {
                    write!(stdout, ", last failure {class:?}")?;
                }
                writeln!(stdout)?;
            }
        }
        Reply::Retired { items, next } => {
            if items.is_empty() {
                writeln!(stdout, "No retired attempts on this page.")?;
            }
            for item in items {
                writeln!(
                    stdout,
                    "{}  {:?} {:?}  {:?} ({} failures, retired at {} ms)",
                    item.attempt_id,
                    item.kind,
                    item.subject_key,
                    item.failure_class,
                    item.count,
                    item.retired_at_millis.0
                )?;
                if let Some(detail) = item.last_failure {
                    writeln!(stdout, "  {detail:?}")?;
                }
            }
            if let Some(cursor) = next {
                writeln!(
                    stdout,
                    "Next page: codex-router central engine retired --after {cursor}"
                )?;
            }
        }
        Reply::Retried {} => writeln!(stdout, "Attempt returned to the engine for retry.")?,
        Reply::Discarded {} => writeln!(stdout, "Retired attempt discarded.")?,
        Reply::Refused { reason } => match reason {
            Refusal::NotPermitted {} => writeln!(
                stdout,
                "Sign in as an organization owner with permission to repair work."
            )?,
            Refusal::SecondFactorRequired { within_seconds } => writeln!(
                stdout,
                "Sign in with a second factor and retry within {within_seconds} seconds."
            )?,
            Refusal::Conflict {} => writeln!(
                stdout,
                "This operation ID belongs to another request. Check the original action and attempt ID."
            )?,
            Refusal::NotFound {} => writeln!(
                stdout,
                "Attempt not found. Check codex-router central engine retired."
            )?,
            Refusal::NotRetired {} => writeln!(
                stdout,
                "Attempt is still failing. Check codex-router central engine health."
            )?,
            Refusal::DiscardUnsupported {} => writeln!(
                stdout,
                "This kind of work cannot be discarded. Check the failure before retrying."
            )?,
            Refusal::Stale {} => writeln!(
                stdout,
                "The subject changed. Refresh the retired list before acting."
            )?,
            Refusal::SubjectUnreadable {} => writeln!(
                stdout,
                "The subject state cannot be read. Inspect the stored state before retrying."
            )?,
        },
    }
    Ok(())
}

#[cfg(test)]
#[path = "engine_test.rs"]
mod tests;
