#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The schedule tools' wording. Every description states the UTC 5-minute grid, that `endsAt`
//! is required and may be `none`, that an own thread is the schedule's alone forever (disabling
//! does not release it), that a run is retried up to 3 times at the next three 5-minute marks
//! and opens a session that is not open, and that errors and refusals never echo instruction
//! text or secrets. Refusals and errors name codes, fields, identities and states only; the
//! renderings that show instruction text are a schedule or run shown to a caller Central
//! allowed to see it.
use super::{
    LostAnswer, MessageCallerRefusal, MessageFrontRefusal, ScheduleToolRefusal, ScheduleToolResult,
};
use crate::message_tools::{
    SESSION_NOT_ADMITTED_NEXT_STEP, SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP,
};
use serde::Serialize;
use workspace_model::Timestamp;
use workspace_model::s4b_schedule_wire::{
    MissedReason, ScheduleAnswer, ScheduleEnd, ScheduleLifecycleState, ScheduleNextAction,
    ScheduleOperationError, ScheduleRunStateKind, ScheduleRunSummaryView, ScheduleSummaryView,
    ThreadOwnership,
};

macro_rules! schedule_rules {
    () => {
        " Schedule times sit on the UTC 5-minute grid: an off-grid time is refused, never \
         rounded. endsAt is required when creating and may be {\"kind\":\"none\"}. A schedule \
         with threadOwnership ownThread owns its thread exclusively, forever: disabling it does \
         not release the thread. Each run is tried at its mark and retried up to 3 times at the \
         next three 5-minute marks (15 minutes in all), then recorded as missed; a run opens its \
         session automatically when the session is not open. Errors and refusals name codes, \
         fields and ids only; they never echo instruction text or secrets. Report your own \
         harness session ID as callerSessionId."
    };
}

pub const SCHEDULE_CREATE_DESCRIPTION: &str = concat!(
    "Creates a schedule that prompts an exact machineId and sessionId with your instruction at \
     each occurrence. runTimeoutSeconds (1 to 604800, 3600 by default) bounds a run once its \
     turn is accepted; a timed-out session is never stopped. One run at a time: a firing while \
     the previous run is still running is missed. Give operationId to retry safely; the same \
     id is answered once.",
    schedule_rules!()
);
pub const SCHEDULE_LIST_DESCRIPTION: &str = concat!(
    "Lists the schedules you may see, without their instructions (schedule_show returns one), \
     50 per page by default (at most 100); filter by state, target or creator and continue \
     with afterScheduleId.",
    schedule_rules!()
);
pub const SCHEDULE_SHOW_DESCRIPTION: &str = concat!(
    "Shows one schedule: its target, thread ownership, timing, end, instruction, state and \
     next due time.",
    schedule_rules!()
);
pub const SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION: &str = concat!(
    "Changes the instruction later runs send. Runs already recorded keep the text they froze. \
     Its creator, its target session or the owner may change it.",
    schedule_rules!()
);
pub const SCHEDULE_UPDATE_TIMING_DESCRIPTION: &str = concat!(
    "Change future timing and end on the UTC five-minute grid. A disabled schedule stays disabled.",
    schedule_rules!()
);
pub const SCHEDULE_UPDATE_TIMEOUT_DESCRIPTION: &str = concat!(
    "Changes how long later runs may take once their turn is accepted (1 to 604800 seconds). \
     Its creator, its target session or the owner may change it.",
    schedule_rules!()
);
pub const SCHEDULE_DISABLE_DESCRIPTION: &str = concat!(
    "Disables one schedule so it fires no more until enabled. Its creator, its target session \
     or the owner may disable it.",
    schedule_rules!()
);
pub const SCHEDULE_ENABLE_DESCRIPTION: &str = concat!(
    "Enables one disabled schedule from its next mark on the grid. A finished schedule never \
     fires again.",
    schedule_rules!()
);
pub const SCHEDULE_RUNS_LIST_DESCRIPTION: &str = concat!(
    "Lists the run log: what ran, where, when and how it ended, without the instructions the \
     runs froze (schedule_run_show returns one), 50 per page by default (at most 100); filter \
     by scheduleId or state and continue with afterRunId.",
    schedule_rules!()
);
pub const SCHEDULE_RUN_SHOW_DESCRIPTION: &str = concat!(
    "Shows one run: the instruction it froze, its session, its tries, and how it ended.",
    schedule_rules!()
);

/// Every schedule tool's `/mcp/coordination` name and description, in CLI order.
pub const SCHEDULE_CREATE_INSTRUCTION_DESCRIPTION: &str = concat!(
    "create instruction. Use a reusable schedule instruction and its immutable history.",
    schedule_rules!()
);
pub const SCHEDULE_UPDATE_INSTRUCTION_TEMPLATE_DESCRIPTION: &str = concat!(
    "update instruction template. Use a reusable schedule instruction and its immutable history.",
    schedule_rules!()
);
pub const SCHEDULE_SHOW_INSTRUCTION_DESCRIPTION: &str = concat!(
    "show instruction. Use a reusable schedule instruction and its immutable history.",
    schedule_rules!()
);
pub const SCHEDULE_LIST_INSTRUCTIONS_DESCRIPTION: &str = concat!(
    "list instructions. Use a reusable schedule instruction and its immutable history.",
    schedule_rules!()
);
pub const SCHEDULE_LIST_INSTRUCTION_REVISIONS_DESCRIPTION: &str = concat!(
    "list instruction revisions. Use a reusable schedule instruction and its immutable history.",
    schedule_rules!()
);
pub const SCHEDULE_EXPORT_DESCRIPTION: &str = concat!(
    "export. Export disabled JSONL without destination bindings.",
    schedule_rules!()
);
pub const SCHEDULE_IMPORT_DESCRIPTION: &str = concat!(
    "import. Rebind to a live target, always disabled.",
    schedule_rules!()
);
pub const SCHEDULE_TOOLS: [(&str, &str); 17] = [
    (
        "schedule_create_instruction",
        SCHEDULE_CREATE_INSTRUCTION_DESCRIPTION,
    ),
    (
        "schedule_update_instruction_template",
        SCHEDULE_UPDATE_INSTRUCTION_TEMPLATE_DESCRIPTION,
    ),
    (
        "schedule_show_instruction",
        SCHEDULE_SHOW_INSTRUCTION_DESCRIPTION,
    ),
    (
        "schedule_list_instructions",
        SCHEDULE_LIST_INSTRUCTIONS_DESCRIPTION,
    ),
    (
        "schedule_list_instruction_revisions",
        SCHEDULE_LIST_INSTRUCTION_REVISIONS_DESCRIPTION,
    ),
    ("schedule_export", SCHEDULE_EXPORT_DESCRIPTION),
    ("schedule_import", SCHEDULE_IMPORT_DESCRIPTION),
    ("schedule_create", SCHEDULE_CREATE_DESCRIPTION),
    ("schedule_list", SCHEDULE_LIST_DESCRIPTION),
    ("schedule_show", SCHEDULE_SHOW_DESCRIPTION),
    (
        "schedule_update_instruction",
        SCHEDULE_UPDATE_INSTRUCTION_DESCRIPTION,
    ),
    (
        "schedule_update_timeout",
        SCHEDULE_UPDATE_TIMEOUT_DESCRIPTION,
    ),
    ("schedule_update_timing", SCHEDULE_UPDATE_TIMING_DESCRIPTION),
    ("schedule_disable", SCHEDULE_DISABLE_DESCRIPTION),
    ("schedule_enable", SCHEDULE_ENABLE_DESCRIPTION),
    ("schedule_runs_list", SCHEDULE_RUNS_LIST_DESCRIPTION),
    ("schedule_run_show", SCHEDULE_RUN_SHOW_DESCRIPTION),
];

pub const SCHEDULE_CLI_HELP: &str = concat!(
    "  schedule create --target PAIR_JSON --thread-ownership ownThread|existingSession --timing JSON --ends-at JSON --instruction TEXT [--run-timeout-seconds N] [--catch-up-on-reconnect] [--instruction-template-id UUID] [--instruction-revision N] [--operation-id UUID] [--json]\n",
    "  schedule list [--state active|disabled|finished] [--target PAIR_JSON] [--creator JSON] [--limit N] [--after-schedule-id UUID] [--json]\n",
    "  schedule show --schedule-id UUID [--json]\n",
    "  schedule update-instruction --schedule-id UUID --instruction TEXT [--operation-id UUID] [--json]\n",
    "  schedule create-instruction --name NAME --body TEXT [--operation-id UUID] [--json]\n",
    "  schedule update-instruction-template --instruction-id UUID --body TEXT [--operation-id UUID] [--json]\n",
    "  schedule show-instruction --instruction-id UUID [--revision N] [--json]\n",
    "  schedule list-instructions [--after-instruction-id UUID] [--limit N] [--json]\n",
    "  schedule list-instruction-revisions --instruction-id UUID [--after-revision N] [--limit N] [--json]\n",
    "  schedule export --schedule-id UUID --file PATH [--json]\n",
    "  schedule import --file PATH --target PAIR_JSON [--operation-id UUID] [--json]\n",
    "  schedule update-timing --schedule-id UUID --timing JSON --ends-at JSON [--operation-id UUID] [--json]\n",
    "  schedule update-timeout --schedule-id UUID --run-timeout-seconds N [--operation-id UUID] [--json]\n",
    "  schedule disable|enable --schedule-id UUID [--operation-id UUID] [--json]\n",
    "  schedule runs list [--schedule-id UUID] [--state STATE] [--limit N] [--after-run-id UUID] [--json]\n",
    "  schedule runs show --run-id UUID [--json]\n",
    "  Times sit on the UTC 5-minute grid (off-grid refused, never rounded); --ends-at is required and may be {\"kind\":\"none\"};\n",
    "  an ownThread schedule owns its thread forever (disabling does not release it); a run retries up to 3 times at the\n",
    "  next three 5-minute marks (15 minutes) and opens an unloaded session; errors never echo instruction text or secrets.\n",
);

pub fn schedule_answer_text(result: &ScheduleToolResult<ScheduleAnswer>) -> String {
    let answer = match result {
        ScheduleToolResult::Returned(answer) => answer,
        ScheduleToolResult::Refused(refusal) => return refusal.to_string(),
    };
    match answer {
        ScheduleAnswer::Exported { jsonl, .. } => jsonl.clone(),
        ScheduleAnswer::InstructionCreated { .. }
        | ScheduleAnswer::InstructionRevised { .. }
        | ScheduleAnswer::InstructionShown { .. }
        | ScheduleAnswer::InstructionsListed { .. }
        | ScheduleAnswer::RevisionsListed { .. }
        | ScheduleAnswer::Imported { .. } => {
            serde_json::to_string_pretty(answer).unwrap_or_default()
        }
        ScheduleAnswer::Created {
            operation_id,
            schedule,
        } => format!(
            "Created schedule {}.\n{}\nOperation id {}.",
            schedule.schedule_id(),
            schedule_text(schedule),
            operation_id.as_str()
        ),
        ScheduleAnswer::Listed {
            schedules,
            next_after_schedule_id,
            ..
        } => page_text(
            schedules.iter().map(|schedule| {
                format!(
                    "{} · {} · {}",
                    schedule.schedule_id(),
                    lifecycle_text(schedule.state()),
                    due_text(schedule.next_due_at().as_ref())
                )
            }),
            "No schedules.",
            next_after_schedule_id
                .as_ref()
                .map(|after| format!("More: continue with afterScheduleId {after}.")),
        ),
        ScheduleAnswer::Shown {
            schedule,
            instruction,
        } => format!(
            "{}\nInstruction:\n{}",
            schedule_text(schedule),
            instruction.as_str()
        ),
        ScheduleAnswer::InstructionUpdated { schedule, .. } => format!(
            "Instruction updated. Later runs send it; runs already recorded keep their text.\n{}",
            schedule_text(schedule)
        ),
        ScheduleAnswer::TimingUpdated { schedule, .. } => {
            format!("Timing updated.\n{}", schedule_text(schedule))
        }
        ScheduleAnswer::TimeoutUpdated { schedule, .. } => format!(
            "Run timeout updated to {} seconds for later runs.\n{}",
            schedule.run_timeout_seconds().seconds(),
            schedule_text(schedule)
        ),
        ScheduleAnswer::Disabled { schedule, .. } => {
            let thread = match schedule.thread_ownership() {
                ThreadOwnership::OwnThread => " It still owns its thread.",
                ThreadOwnership::ExistingSession => "",
            };
            format!(
                "Disabled schedule {}: it fires no more until enabled.{thread}",
                schedule.schedule_id()
            )
        }
        ScheduleAnswer::Enabled { schedule, .. } => match schedule.state() {
            ScheduleLifecycleState::Finished => format!(
                "Enabled schedule {}, but it was past its last occurrence: it is finished and \
                 never fires again.",
                schedule.schedule_id()
            ),
            ScheduleLifecycleState::Active | ScheduleLifecycleState::Disabled => format!(
                "Enabled schedule {} · {}.",
                schedule.schedule_id(),
                due_text(schedule.next_due_at().as_ref())
            ),
        },
        ScheduleAnswer::RunsListed {
            runs,
            next_after_run_id,
            ..
        } => page_text(
            runs.iter().map(run_line),
            "No runs.",
            next_after_run_id
                .as_ref()
                .map(|after| format!("More: continue with afterRunId {}.", after.as_str())),
        ),
        ScheduleAnswer::RunShown {
            run,
            frozen_instruction,
        } => format!(
            "{}\nInstruction:\n{}",
            run_line(run),
            frozen_instruction.as_str()
        ),
    }
}

/// A page's rows, or its empty line, then the continuation whenever Central named one: an
/// empty page can still have more after it.
fn page_text(
    rows: impl Iterator<Item = String>,
    empty: &str,
    continuation: Option<String>,
) -> String {
    let mut lines: Vec<String> = rows.collect();
    if lines.is_empty() {
        lines.push(empty.to_owned());
    }
    lines.extend(continuation);
    lines.join("\n")
}

/// One schedule's summary; only `show` adds its instruction.
fn schedule_text(schedule: &ScheduleSummaryView) -> String {
    let ownership = match schedule.thread_ownership() {
        ThreadOwnership::OwnThread => "its own thread",
        ThreadOwnership::ExistingSession => "an existing session",
    };
    let ends = match schedule.ends_at() {
        ScheduleEnd::None {} => "never ends".to_owned(),
        ScheduleEnd::At { at } => format!("ends {}", at.to_rfc3339()),
    };
    format!(
        "Schedule {} · {} · {}\nTarget session {} on machine {}, in {ownership}.\nTiming {} · {ends} · run timeout {} seconds.",
        schedule.schedule_id(),
        lifecycle_text(schedule.state()),
        due_text(schedule.next_due_at().as_ref()),
        schedule.target().session_id,
        schedule.target().machine_id,
        wire_text(schedule.timing()),
        schedule.run_timeout_seconds().seconds(),
    )
}

/// One run's state line, naming where it ran; it never carries the frozen instruction.
fn run_line(run: &ScheduleRunSummaryView) -> String {
    let retries = run.retry_count().get();
    let parts: Vec<String> = [
        Some(format!(
            "Run {} of schedule {}",
            run.run_id().as_str(),
            run.schedule_id()
        )),
        Some(format!(
            "session {} on machine {}",
            run.run_session_id().unwrap_or_else(|| run.session_id()),
            run.machine_id()
        )),
        Some(format!("due {}", run.due_at().to_rfc3339())),
        Some(run_state_text(run.state()).to_owned()),
        (retries > 0).then(|| format!("retries used {retries}")),
        run.started_at()
            .map(|started| format!("started {}", started.to_rfc3339())),
        run.finished_at()
            .map(|ended| format!("ended {}", ended.to_rfc3339())),
        run.missed_reason()
            .map(|reason| missed_text(reason).to_owned()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut line = parts.join(" · ");
    if let Some(summary) = run.run_summary() {
        line.push('\n');
        line.push_str(summary.as_str());
    }
    match run.failure_summary() {
        Some(summary) => format!("{line}\nFailure: {}", summary.as_str()),
        None => line,
    }
}

fn wire_text(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "unreadable".to_owned())
}

fn due_text(next_due_at: Option<&Timestamp>) -> String {
    next_due_at.map_or_else(
        || "no next run".to_owned(),
        |due| format!("next run {}", due.to_rfc3339()),
    )
}

fn lifecycle_text(state: ScheduleLifecycleState) -> &'static str {
    match state {
        ScheduleLifecycleState::Active => "active",
        ScheduleLifecycleState::Disabled => "disabled",
        ScheduleLifecycleState::Finished => "finished: it never fires again",
    }
}

fn run_state_text(state: ScheduleRunStateKind) -> &'static str {
    match state {
        ScheduleRunStateKind::Due => "due: not sent yet",
        ScheduleRunStateKind::Starting => "starting: sent to the Mac",
        ScheduleRunStateKind::Retrying => "retrying at the next 5-minute mark",
        ScheduleRunStateKind::Running => "running: the session accepted the turn",
        ScheduleRunStateKind::Finished => "finished",
        ScheduleRunStateKind::TimedOut => "timed out: the session was not stopped",
        ScheduleRunStateKind::Failed => "failed",
        ScheduleRunStateKind::Missed => "missed",
        ScheduleRunStateKind::StartUnconfirmed => "start unconfirmed",
    }
}

/// Why a run was missed. A start-condition reason is the condition Central last saw, which
/// may be at the first pickup after the retry window with no try ever made, so none is said to
/// be a try's result, or to hold at every try.
fn missed_text(reason: MissedReason) -> &'static str {
    match reason {
        MissedReason::CentralBusy => "Central busy",
        MissedReason::MacOffline => "Mac offline",
        MissedReason::SessionBusy => "session busy",
        MissedReason::InternalFault => "internal fault on the Mac",
        MissedReason::SessionBlocked => "session blocked",
        MissedReason::SessionClosed => "session closed",
        MissedReason::SessionGone => "session gone",
        MissedReason::PreviousRunStillRunning => "the previous run was still running",
        MissedReason::RetryWindowExpired => "taken up after its 15-minute retry window",
    }
}

/// The one step the error names, said as something the caller can do with what it holds: a
/// schedule it can show only when the error names one. An uncertain create names none, and a
/// list row carries no operationId, so the list cannot prove whether that create was made: the
/// caller is never told to repeat it under a new operationId, which could make it twice.
fn next_action_text(error: &ScheduleOperationError) -> String {
    match error.next_action {
        ScheduleNextAction::FixRequest => {
            "Correct the named field and send again with a new operationId.".to_owned()
        }
        ScheduleNextAction::RefreshThenDecide => match &error.schedule_id {
            Some(schedule_id) => format!(
                "Run schedule_show for schedule {schedule_id}, then decide again with a new \
                 operationId."
            ),
            None => "Run schedule_list (filtered by target) to inspect existing schedules. List \
                     rows do not carry operationId, so do not repeat schedule_create with a new \
                     operationId unless you confirm the schedule is absent; if unsure, ask the \
                     owner."
                .to_owned(),
        },
        ScheduleNextAction::RetrySameOperation => {
            "Send the same request again with the same operationId.".to_owned()
        }
        ScheduleNextAction::RetryRequest => "Send the same request again.".to_owned(),
        ScheduleNextAction::ChooseAnotherThread => {
            "Target another session, or use the schedule that owns this thread.".to_owned()
        }
        ScheduleNextAction::AskOwner => {
            "Only the schedule's creator, its target session or the owner may do this.".to_owned()
        }
        ScheduleNextAction::NoneNeeded => "Nothing to do.".to_owned(),
    }
}

#[cfg(test)]
#[path = "schedule_tool_text_test.rs"]
mod tests;

impl std::error::Error for ScheduleToolRefusal {}

impl std::fmt::Display for ScheduleToolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Self::AnswerLost(LostAnswer::Write { operation_id }) = self {
            return write!(
                formatter,
                "The answer was lost after the request left this Mac. Send the same request again \
                 with operationId {}: Central answers a repeated operationId once, with what it \
                 recorded, so it never makes a second schedule. Do not send it without that \
                 operationId.",
                operation_id.as_str()
            );
        }
        let message = match self {
            Self::InvalidArguments => "Use the arguments listed for this schedule tool.",
            Self::InvalidCaller => {
                "Provide a valid session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
            }
            Self::Caller(reason) => match reason {
                MessageCallerRefusal::CallerRequired => {
                    "Report your current session id: set SWITCHBOARD_SESSION_ID and verify with `agent-collaboration whoami`."
                }
                MessageCallerRefusal::SessionClosed => {
                    "Calling session closed. Use an open session for this operation."
                }
                MessageCallerRefusal::UnknownSession => {
                    return write!(
                        formatter,
                        "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
                    );
                }
                MessageCallerRefusal::AmbiguousSession => {
                    "Two sessions on this Mac match the reported id. Set SWITCHBOARD_SESSION_ID to a unique session id."
                }
                MessageCallerRefusal::CouldNotTell => {
                    "This Mac could not verify that the reported session exists."
                }
            },
            Self::Front(reason) => match reason {
                MessageFrontRefusal::AwaitingFirstRead => "Waiting for the first enrollment check.",
                MessageFrontRefusal::NotEnrolled => "This Mac is not enrolled.",
                MessageFrontRefusal::EnrollmentEnded => "This Mac's enrollment ended.",
                MessageFrontRefusal::MetadataUnreadable => {
                    "This Mac's enrollment status could not be read."
                }
                MessageFrontRefusal::Starting => "The Router's link to Central is starting.",
                MessageFrontRefusal::Restarting => {
                    "The Router's link to Central is restarting. Try again when it is ready."
                }
                MessageFrontRefusal::EnrollmentMismatch => {
                    "This Mac is enrolled in another organization or sign-in deployment."
                }
                MessageFrontRefusal::ShuttingDown => "The Router is shutting down.",
                MessageFrontRefusal::CouldNotStart => {
                    "The Router's link to Central could not start."
                }
            },
            Self::NoCentralLink => "This Router has no link to Central.",
            Self::SessionNotAdmitted => {
                return write!(
                    formatter,
                    "{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}"
                );
            }
            Self::OperationIdUnavailable => "This Mac could not create an operation id.",
            Self::UnexpectedReply => "Central returned a reply for a different schedule request.",
            // A write's lost answer, which names its operation id, returned above.
            Self::AnswerLost(LostAnswer::Write { .. } | LostAnswer::Read {}) => {
                "The answer was lost after the request left this Mac. Nothing was recorded for this read; ask again."
            }
            Self::WaitLineDeadline => "The queue wait timed out. Nothing was sent. Try again.",
            Self::LinkChanged => {
                "The Central link changed. Nothing was sent. Retry on the current link."
            }
            Self::RunRetired => "This Router run has retired. Nothing was sent.",
            Self::CentralBusy => "Central is busy. Nothing was sent. Try again.",
            Self::TransportUnavailable => "The Router's schedule tool reply is unavailable.",
            Self::Operation(error) => {
                return write!(formatter, "{error}.\n{}", next_action_text(error));
            }
        };
        formatter.write_str(message)
    }
}
