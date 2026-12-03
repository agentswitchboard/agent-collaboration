//! Fixtures the S4b schedule and run tests share: instants, identifiers, actors, definitions
//! and admitted schedules.
use crate::s4b_run_model::{ScheduleRunRecord, ScheduleRunState};
use crate::s4b_schedule_model::{
    RunTimeoutSeconds, ScheduleActor, ScheduleDefinition, ScheduleEnd, ScheduleRecord,
    ThreadOwnership,
};
use crate::s4b_schedule_rules::admit_schedule;
use central_engine_model::{Context, EngineTime, IdSource};
use workspace_ids::SessionRef;
use workspace_model::automation_timing::TimingRule;

/// An RFC 3339 instant.
pub(crate) fn at(text: &str) -> EngineTime {
    text.parse().unwrap()
}

/// UUIDv7 identifiers counting up from the given step, like a driver's injected source.
pub(crate) struct SequenceIds(pub u64);
impl IdSource for SequenceIds {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0 += 1;
        format!("01890f2e-7b4c-7cc0-98c4-{:012x}", self.0)
            .parse()
            .unwrap()
    }
}

/// A broken source that hands out UUIDv4 identifiers.
pub(crate) struct VersionFourIds;
impl IdSource for VersionFourIds {
    fn next_id(&mut self) -> uuid::Uuid {
        "01890f2e-7b4c-4cc0-98c4-000000000001".parse().unwrap()
    }
}

pub(crate) fn context(now: EngineTime, ids: &mut dyn IdSource) -> Context<'_> {
    Context { now, ids }
}

pub(crate) fn session(name: &str) -> SessionRef {
    SessionRef {
        machine_id: "01890f2e-7b4c-7cc0-98c4-0000000000aa".parse().unwrap(),
        session_id: name.to_owned().try_into().unwrap(),
    }
}

/// The session every fixture schedule targets.
pub(crate) fn target() -> SessionRef {
    session("target")
}

pub(crate) fn as_session(name: &str) -> ScheduleActor {
    ScheduleActor::Session {
        session: session(name),
    }
}

pub(crate) fn owner() -> ScheduleActor {
    ScheduleActor::Owner {
        person_id: "01890f2e-7b4c-7cc0-98c4-0000000000bb".parse().unwrap(),
    }
}

/// A signed-in person without owner rights.
pub(crate) fn person(tail: u8) -> ScheduleActor {
    ScheduleActor::Person {
        person_id: format!("01890f2e-7b4c-7cc0-98c4-0000000000{tail:02x}")
            .parse()
            .unwrap(),
    }
}

pub(crate) fn every(seconds: u32) -> TimingRule {
    TimingRule::Interval { seconds }
}

pub(crate) fn until(text: &str) -> ScheduleEnd {
    ScheduleEnd::At { at: at(text) }
}

pub(crate) fn definition(
    caller: ScheduleActor,
    ownership: ThreadOwnership,
    timing: TimingRule,
    ends_at: ScheduleEnd,
) -> ScheduleDefinition {
    ScheduleDefinition {
        caller,
        target: target(),
        ownership,
        timing,
        instruction: instruction("summarise yesterday's merges"),
        run_timeout: RunTimeoutSeconds::DEFAULT,
        ends_at,
    }
}

pub(crate) fn instruction(text: &str) -> workspace_model::PostText {
    text.to_owned().try_into().unwrap()
}

/// A schedule the session `creator` admitted at `created` on the fixture target, sending to
/// that existing session, with no other schedule there.
pub(crate) fn admitted(timing: TimingRule, ends_at: ScheduleEnd, created: &str) -> ScheduleRecord {
    admit_schedule(
        definition(
            as_session("creator"),
            ThreadOwnership::ExistingSession,
            timing,
            ends_at,
        ),
        [],
        &mut context(at(created), &mut SequenceIds(0x100)),
    )
    .unwrap()
}

/// Every five minutes from 10:00, created at 10:00, with no end.
pub(crate) fn five_minutely() -> ScheduleRecord {
    admitted(every(300), ScheduleEnd::None {}, "2026-12-02T10:00:00Z")
}

/// A run of `schedule` recorded at its first occurrence, in `state`.
pub(crate) fn run_of(schedule: &ScheduleRecord, state: ScheduleRunState) -> ScheduleRunRecord {
    let due = schedule.next_due_at.unwrap();
    ScheduleRunRecord::recorded(
        "01890f2e-7b4c-7cc0-98c4-0000000000e1"
            .to_owned()
            .try_into()
            .unwrap(),
        schedule,
        due,
        state,
        due,
    )
}
