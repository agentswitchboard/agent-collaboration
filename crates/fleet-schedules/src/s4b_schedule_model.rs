#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The S4b schedule vocabulary: who made a schedule and who may change it, whether it owns its
//! own thread, when it ends, its run timeout, the stored schedule, and every typed refusal.
//! Stored values decode strictly: an unknown field or an impossible combination is refused.
use central_engine_model::{
    EngineTime, IdSource, RefusalTag, aligned_at_or_after, on_five_minute_grid, supported_time,
};
use serde::{Deserialize, Serialize};
use workspace_ids::{AutomationId, PersonId, SessionRef};
use workspace_model::PostText;
use workspace_model::automation_timing::TimingRule;
use workspace_model::central_mail::TimingRequirement;
use workspace_model::s4b_schedule_wire::{FreshSessionLaunchConfig, InstructionId, RunSessionMode};

/// The UTC grid every schedule time sits on.
pub const GRID_SECONDS: u32 = 300;

/// Who made a schedule. Recorded on the schedule and checked when it is changed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleCreator {
    /// An agent session.
    Session { session: SessionRef },
    /// A signed-in person.
    Person { person_id: PersonId },
}

/// Who asks for a change, as proven by the boundary that received the request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleActor {
    /// An agent session.
    Session { session: SessionRef },
    /// A signed-in person without owner rights.
    Person { person_id: PersonId },
    /// A signed-in person with owner rights.
    Owner { person_id: PersonId },
}

impl ScheduleActor {
    /// The creator this actor is recorded as when it creates a schedule.
    #[must_use]
    pub fn as_creator(&self) -> ScheduleCreator {
        match self {
            Self::Session { session } => ScheduleCreator::Session {
                session: session.clone(),
            },
            Self::Person { person_id } | Self::Owner { person_id } => ScheduleCreator::Person {
                person_id: person_id.clone(),
            },
        }
    }
}

/// Whether a schedule runs in a thread of its own or sends to an existing session (owner,
/// 23 November). A schedule's own thread belongs to it alone, even while it is disabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThreadOwnership {
    OwnThread,
    ExistingSession,
}

/// Where a schedule is in its life. Only a finished schedule never fires again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleLifecycleState {
    Active,
    Disabled,
    Finished,
}

/// When a schedule ends. Required on creation; `None` means it never ends (owner, 16 November).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleEnd {
    /// Written as an empty struct variant so a stored or requested `none` with any other
    /// field is refused.
    None {},
    /// Inclusive: an occurrence at `at` still fires, and nothing after it does.
    At { at: EngineTime },
}

impl ScheduleEnd {
    /// Whether an occurrence at `due` is within the end.
    #[must_use]
    pub fn allows(self, due: EngineTime) -> bool {
        match self {
            Self::None {} => true,
            Self::At { at } => due <= at,
        }
    }
}

/// How long a run may take once its turn is accepted, frozen onto each run when it starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct RunTimeoutSeconds(u32);

impl RunTimeoutSeconds {
    /// One hour, today's default on the Mac.
    pub const DEFAULT: Self = Self(3_600);
    /// Seven days.
    pub const MAX_SECONDS: u32 = 604_800;

    #[must_use]
    pub fn seconds(self) -> u32 {
        self.0
    }

    #[must_use]
    pub fn duration(self) -> chrono::Duration {
        chrono::Duration::seconds(i64::from(self.0))
    }
}

impl Default for RunTimeoutSeconds {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TryFrom<u32> for RunTimeoutSeconds {
    type Error = ScheduleRefusal;
    fn try_from(seconds: u32) -> Result<Self, Self::Error> {
        if (1..=Self::MAX_SECONDS).contains(&seconds) {
            Ok(Self(seconds))
        } else {
            Err(ScheduleRefusal::invalid("runTimeoutSeconds"))
        }
    }
}

impl From<RunTimeoutSeconds> for u32 {
    fn from(value: RunTimeoutSeconds) -> Self {
        value.0
    }
}

/// A request to create a schedule, before any rule has been applied.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleDefinition {
    pub caller: ScheduleActor,
    pub target: SessionRef,
    pub ownership: ThreadOwnership,
    pub timing: TimingRule,
    pub instruction: PostText,
    pub run_timeout: RunTimeoutSeconds,
    /// Required: the caller says `none` or names the last time it may fire.
    pub ends_at: ScheduleEnd,
}

/// One stored schedule. Decoding goes through its unchecked fields and the record's rules.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "ScheduleRecordFields")]
pub struct ScheduleRecord {
    pub catch_up_on_reconnect: bool,
    pub run_session_mode: RunSessionMode,
    pub fresh_launch: Option<FreshSessionLaunchConfig>,
    pub instruction_template_id: Option<InstructionId>,
    pub instruction_revision: Option<u32>,
    pub schedule_id: AutomationId,
    pub target: SessionRef,
    pub ownership: ThreadOwnership,
    pub timing: TimingRule,
    pub instruction: PostText,
    pub run_timeout: RunTimeoutSeconds,
    pub state: ScheduleLifecycleState,
    pub creator: ScheduleCreator,
    pub created_at: EngineTime,
    /// The first five-minute mark at or after creation or a timing edit; every occurrence counts from it.
    pub anchor_at: EngineTime,
    /// The next occurrence to fire; only an active schedule has one.
    pub next_due_at: Option<EngineTime>,
    /// Every occurrence at or before this time has been handled or skipped.
    pub evaluated_through_at: Option<EngineTime>,
    pub ends_at: ScheduleEnd,
    pub updated_at: EngineTime,
}

/// The stored shape before its cross-field rules are checked.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScheduleRecordFields {
    catch_up_on_reconnect: bool,
    run_session_mode: RunSessionMode,
    fresh_launch: Option<FreshSessionLaunchConfig>,
    instruction_template_id: Option<InstructionId>,
    instruction_revision: Option<u32>,
    schedule_id: AutomationId,
    target: SessionRef,
    ownership: ThreadOwnership,
    timing: TimingRule,
    instruction: PostText,
    run_timeout: RunTimeoutSeconds,
    state: ScheduleLifecycleState,
    creator: ScheduleCreator,
    created_at: EngineTime,
    anchor_at: EngineTime,
    next_due_at: Option<EngineTime>,
    evaluated_through_at: Option<EngineTime>,
    ends_at: ScheduleEnd,
    updated_at: EngineTime,
}

impl TryFrom<ScheduleRecordFields> for ScheduleRecord {
    type Error = ScheduleRefusal;
    fn try_from(fields: ScheduleRecordFields) -> Result<Self, Self::Error> {
        let record = Self {
            catch_up_on_reconnect: fields.catch_up_on_reconnect,
            run_session_mode: fields.run_session_mode,
            fresh_launch: fields.fresh_launch,
            instruction_template_id: fields.instruction_template_id,
            instruction_revision: fields.instruction_revision,
            schedule_id: fields.schedule_id,
            target: fields.target,
            ownership: fields.ownership,
            timing: fields.timing,
            instruction: fields.instruction,
            run_timeout: fields.run_timeout,
            state: fields.state,
            creator: fields.creator,
            created_at: fields.created_at,
            anchor_at: fields.anchor_at,
            next_due_at: fields.next_due_at,
            evaluated_through_at: fields.evaluated_through_at,
            ends_at: fields.ends_at,
            updated_at: fields.updated_at,
        };
        record.check()?;
        Ok(record)
    }
}

impl ScheduleRecord {
    /// The rules every stored schedule keeps; the machine never writes a record that breaks one.
    pub(crate) fn check(&self) -> Result<(), ScheduleRefusal> {
        let valid_mode = match (self.run_session_mode, &self.fresh_launch) {
            (RunSessionMode::OwnThread, None) => self.ownership == ThreadOwnership::OwnThread,
            (RunSessionMode::ExistingSession, None) => {
                self.ownership == ThreadOwnership::ExistingSession
            }
            (RunSessionMode::FreshSessionPerRun, Some(config)) => config.valid(),
            _ => false,
        };
        if !valid_mode
            || self
                .instruction_revision
                .is_some_and(|r| r == 0 || self.instruction_template_id.is_none())
        {
            return Err(ScheduleRefusal::invalid("instruction"));
        }
        for (field, time) in [
            ("createdAt", Some(self.created_at)),
            ("anchorAt", Some(self.anchor_at)),
            ("nextDueAt", self.next_due_at),
            ("evaluatedThroughAt", self.evaluated_through_at),
            ("updatedAt", Some(self.updated_at)),
        ] {
            if time.is_some_and(|time| !supported_time(time)) {
                return Err(ScheduleRefusal::out_of_range(field));
            }
        }
        if !on_five_minute_grid(self.anchor_at)
            || self.anchor_at < self.created_at
            || aligned_at_or_after(self.updated_at, GRID_SECONDS)
                .is_none_or(|last| self.anchor_at > last)
        {
            return Err(ScheduleRefusal::invalid("anchorAt"));
        }
        if self.updated_at < self.created_at {
            return Err(ScheduleRefusal::invalid("updatedAt"));
        }
        if let ScheduleEnd::At { at } = self.ends_at
            && (!on_five_minute_grid(at) || at <= self.created_at)
        {
            return Err(ScheduleRefusal::invalid("endsAt"));
        }
        let due_matches_state = match self.state {
            ScheduleLifecycleState::Active => self.next_due_at.is_some(),
            ScheduleLifecycleState::Disabled | ScheduleLifecycleState::Finished => {
                self.next_due_at.is_none()
            }
        };
        if !due_matches_state {
            return Err(ScheduleRefusal::invalid("nextDueAt"));
        }
        if let Some(due) = self.next_due_at
            && (!on_five_minute_grid(due)
                || due < self.anchor_at
                || !self.ends_at.allows(due)
                || self
                    .evaluated_through_at
                    .is_some_and(|evaluated| due <= evaluated))
        {
            return Err(ScheduleRefusal::invalid("nextDueAt"));
        }
        if let Some(due) = self.next_due_at
            && !self.is_occurrence(due)?
        {
            return Err(ScheduleRefusal::invalid("nextDueAt"));
        }
        Ok(())
    }

    /// Whether `due` is an occurrence of the schedule's timing rule, counted from its anchor as
    /// the schedule machine counts (the same rule `stored_rows` applies to automation rows), so
    /// a stored next due time the rule never produces cannot fire a run.
    fn is_occurrence(&self, due: EngineTime) -> Result<bool, ScheduleRefusal> {
        let timing_invalid = |_| ScheduleRefusal::invalid("timing");
        Ok(match &self.timing {
            TimingRule::At { at } => due == *at && *at > self.created_at,
            TimingRule::After { .. } => {
                crate::timing::first_due(&self.timing, self.anchor_at).map_err(timing_invalid)?
                    == Some(due)
            }
            TimingRule::Interval { seconds } => {
                due.signed_duration_since(self.anchor_at)
                    .num_seconds()
                    .checked_rem(i64::from(*seconds))
                    == Some(0)
            }
            // A cron occurrence is strictly after creation (admission asks for the first one
            // after `created_at`), and `due` is one exactly when the first occurrence after the
            // second before it is `due` itself. The search starts from that second, not from the
            // anchor: the calculator searches strictly after the later of the two, which would
            // skip a first occurrence that falls on the anchor (`*/5` created at 10:02).
            TimingRule::Cron { .. } => {
                let before = due
                    .checked_sub_signed(chrono::Duration::seconds(1))
                    .ok_or_else(|| ScheduleRefusal::out_of_range("nextDueAt"))?;
                due > self.created_at
                    && self
                        .timing
                        .next_due(before, Some(before))
                        .map_err(timing_invalid)?
                        == Some(due)
            }
        })
    }
}

/// Every reason a schedule request, change or run step is refused.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScheduleRefusal {
    /// The named field breaks a timing rule; never rounded.
    TimingViolation {
        field: String,
        requirement: TimingRequirement,
    },
    /// The named time is outside Central's supported range.
    TimeOutOfRange { field: String },
    /// The named field does not hold a valid value.
    InvalidInput { field: String },
    /// The timing has no occurrence within the schedule's end.
    NoOccurrence {},
    /// The target is a schedule's own thread; no other schedule may run in it or send to it.
    ThreadOwnedBySchedule { schedule_id: AutomationId },
    /// An own-thread schedule needs a thread no other schedule uses; this one already does.
    ThreadHasSchedule { schedule_id: AutomationId },
    /// Only the creator, the target session or a person with owner rights may change it.
    NotAuthorized {},
    /// The injected identifier source gave something other than a UUIDv7.
    InvalidIdentifier {},
}

impl ScheduleRefusal {
    pub(crate) fn timing(field: &str, requirement: TimingRequirement) -> Self {
        Self::TimingViolation {
            field: field.to_owned(),
            requirement,
        }
    }
    pub(crate) fn out_of_range(field: &str) -> Self {
        Self::TimeOutOfRange {
            field: field.to_owned(),
        }
    }
    pub(crate) fn invalid(field: &str) -> Self {
        Self::InvalidInput {
            field: field.to_owned(),
        }
    }
}

impl std::fmt::Display for ScheduleRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.refusal_tag())
    }
}

impl RefusalTag for ScheduleRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::TimingViolation { .. } => "timing_violation",
            Self::TimeOutOfRange { .. } => "time_out_of_range",
            Self::InvalidInput { .. } => "invalid_input",
            Self::NoOccurrence {} => "no_occurrence",
            Self::ThreadOwnedBySchedule { .. } => "thread_owned_by_schedule",
            Self::ThreadHasSchedule { .. } => "thread_has_schedule",
            Self::NotAuthorized {} => "not_authorized",
            Self::InvalidIdentifier {} => "invalid_identifier",
        }
    }
}

/// Mints one UUIDv7 identifier of the requested kind from the injected source.
pub(crate) fn mint<Id: TryFrom<String>>(ids: &mut dyn IdSource) -> Result<Id, ScheduleRefusal> {
    let raw = ids.next_id();
    if raw.get_version_num() != 7 {
        return Err(ScheduleRefusal::InvalidIdentifier {});
    }
    Id::try_from(raw.hyphenated().to_string()).map_err(|_| ScheduleRefusal::InvalidIdentifier {})
}

#[cfg(test)]
#[path = "s4b_schedule_model_test.rs"]
mod tests;
