//! Fixtures the S4a wake rule and machine tests share: instants, identifiers, callers and
//! admitted wakes.
use crate::s4a_handoff::{HandoffReceipt, HandoffRequest, WakeOrigin};
use crate::s4a_wake_model::{
    OnExistingWake, SavedWakeMessage, TrackedWake, WakeAdmissionRequest, WakeCaller,
};
use crate::s4a_wake_rules::admit_wake;
use central_engine_model::{Context, EngineTime, IdSource};
use workspace_ids::{MessageId, SessionRef};
use workspace_model::automation_timing::{ExpiryRule, TimingRule};
use workspace_model::central_mail::MessageDelivery;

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

/// The session every fixture wake targets.
pub(crate) fn target() -> SessionRef {
    session("target")
}

pub(crate) fn as_session(name: &str) -> WakeCaller {
    WakeCaller::Session {
        session: session(name),
    }
}

pub(crate) fn owner() -> WakeCaller {
    WakeCaller::Owner {
        person_id: "01890f2e-7b4c-7cc0-98c4-0000000000bb".parse().unwrap(),
    }
}

pub(crate) fn request(
    caller: WakeCaller,
    timing: TimingRule,
    expiry: ExpiryRule,
) -> WakeAdmissionRequest {
    WakeAdmissionRequest {
        caller,
        message: SavedWakeMessage {
            target: target(),
            text: "check the build".to_owned().try_into().unwrap(),
            delivery: MessageDelivery::Queue,
            generation_guard: Some("01890f2e-7b4c-7cc0-98c4-0000000000cc".parse().unwrap()),
        },
        timing,
        expiry,
        on_existing: OnExistingWake::Refuse,
    }
}

pub(crate) fn every(seconds: u32) -> TimingRule {
    TimingRule::Interval { seconds }
}

pub(crate) fn until(text: &str) -> ExpiryRule {
    ExpiryRule::At { at: at(text) }
}

/// A wake the session `creator` admitted at `created`, with no other wake in the slot.
pub(crate) fn admitted(
    creator: &str,
    timing: TimingRule,
    expiry: ExpiryRule,
    created: &str,
) -> TrackedWake {
    admit_wake(
        request(as_session(creator), timing, expiry),
        None,
        &mut context(at(created), &mut SequenceIds(0x100)),
    )
    .unwrap()
    .wake
}

/// Every five minutes from 10:05 to 10:30 (exclusive), made by `creator` at 10:00.
pub(crate) fn repeating(creator: &str) -> TrackedWake {
    admitted(
        creator,
        every(300),
        until("2026-12-02T10:30:00Z"),
        "2026-12-02T10:00:00Z",
    )
}

pub(crate) fn handoff() -> HandoffRequest {
    HandoffRequest {
        message_id: message_id(),
        target: target(),
        text: "check the build".to_owned().try_into().unwrap(),
        delivery: MessageDelivery::Auto,
        generation_guard: None,
        origin: WakeOrigin {
            wake_id: "01890f2e-7b4c-7cc0-98c4-0000000000d1".parse().unwrap(),
            occurrence_id: "01890f2e-7b4c-7cc0-98c4-0000000000d2"
                .to_owned()
                .try_into()
                .unwrap(),
        },
    }
}

pub(crate) fn message_id() -> MessageId {
    "01890f2e-7b4c-7cc0-98c4-0000000000d3".parse().unwrap()
}

pub(crate) fn receipt() -> HandoffReceipt {
    HandoffReceipt {
        message_id: message_id(),
        accepted_at: at("2026-12-02T10:06:00Z"),
    }
}
