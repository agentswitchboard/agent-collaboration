//! Tier 2 Hegel property campaign for D111 Option A reattachment transitions on
//! the shipped pure `SessionLifecycle` machine: independent oracle, immutable
//! launch/owner invariants, exact stale-snapshot & terminal preservation,
//! same-address return under later generations, and recorded boundary hit counts.
use std::sync::atomic::{AtomicUsize, Ordering};

use central_engine_model::{EventTag, Transition, TransitionError};
use chrono::SecondsFormat;
use fleet_identity_protocol::{
    AttachmentGeneration, ReattachSessionRefusal, ReattachSessionReply, SessionTime,
};
use hegel::generators as gs;
use workspace_ids::{MachineId, SessionId};

use super::*;
use crate::{
    RegisteredSession, RegisteredSessionRecord, RegisteredSessionState, SessionAttachment,
    SessionMachineRefusal,
};

const CAMPAIGN_CASES: u64 = 400;

const MACHINE_A: &str = "019ac1b0-0000-7000-8000-000000000003";
const ENROLL_A: &str = "019ac1b0-0000-7000-8000-000000000004";
const AGENT_A: &str = "agent-session";
const MACHINE_B: &str = "019ac1b0-0000-7000-8000-000000000013";
const ENROLL_B: &str = "019ac1b0-0000-7000-8000-000000000014";
const AGENT_B: &str = "agent-session-b";
const ENROLL_A2: &str = "019ac1b0-0000-7000-8000-000000000024";
const MACHINE_C: &str = "019ac1b0-0000-7000-8000-000000000033";
const ENROLL_C: &str = "019ac1b0-0000-7000-8000-000000000034";
const AGENT_C: &str = "agent-session-c";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Slot {
    LaunchA,
    HostB,
    HostAEnroll2,
    HostC,
}

impl Slot {
    fn from_draw(value: u8) -> Self {
        match value % 4 {
            0 => Self::LaunchA,
            1 => Self::HostB,
            2 => Self::HostAEnroll2,
            _ => Self::HostC,
        }
    }

    fn machine_id(self) -> MachineId {
        match self {
            Self::LaunchA | Self::HostAEnroll2 => MACHINE_A.parse().unwrap(),
            Self::HostB => MACHINE_B.parse().unwrap(),
            Self::HostC => MACHINE_C.parse().unwrap(),
        }
    }

    fn enrollment_id(self) -> EnrollmentId {
        let raw = match self {
            Self::LaunchA => ENROLL_A,
            Self::HostB => ENROLL_B,
            Self::HostAEnroll2 => ENROLL_A2,
            Self::HostC => ENROLL_C,
        };
        EnrollmentId::try_from(raw.to_owned()).unwrap()
    }

    fn agent_session_id(self) -> SessionId {
        match self {
            Self::LaunchA | Self::HostAEnroll2 => AGENT_A.parse().unwrap(),
            Self::HostB => AGENT_B.parse().unwrap(),
            Self::HostC => AGENT_C.parse().unwrap(),
        }
    }

    fn address(self) -> SessionRef {
        SessionRef {
            machine_id: self.machine_id(),
            session_id: self.agent_session_id(),
        }
    }

    fn address_bit(self) -> u8 {
        match self {
            Self::LaunchA | Self::HostAEnroll2 => 0b001,
            Self::HostB => 0b010,
            Self::HostC => 0b100,
        }
    }

    fn observe(attachment: &SessionAttachment) -> Self {
        for slot in [Self::LaunchA, Self::HostB, Self::HostAEnroll2, Self::HostC] {
            if attachment.machine_id == slot.machine_id()
                && attachment.enrollment_id == slot.enrollment_id()
                && attachment.agent_session_id == slot.agent_session_id()
            {
                return slot;
            }
        }
        panic!("unexpected attachment: {attachment:?}");
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct OracleSession {
    id: &'static str,
    attachment: Slot,
    generation: u64,
    secret: u8,
    confirmed: bool,
    registered_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum OracleState {
    Missing,
    Active(OracleSession),
    Detached(OracleSession, i64),
    Ended(OracleSession, EndedSessionCause, i64),
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Initial {
        secret: u8,
    },
    Recovery {
        secret: u8,
    },
    Confirm,
    Reattach {
        target: Slot,
        expected_generation: u64,
        secret: u8,
    },
    End,
    Revoke,
}

#[derive(Default)]
struct ReattachReach {
    register_initial_ok: AtomicUsize,
    crash_recovery_g1_ok: AtomicUsize,
    crash_recovery_post_return_refused: AtomicUsize,
    confirm_secret_ok: AtomicUsize,
    reattach_missing_refused: AtomicUsize,
    reattach_active_unconfirmed_ok: AtomicUsize,
    reattach_active_confirmed_ok: AtomicUsize,
    reattach_detached_read_ok: AtomicUsize,
    reattach_detached_stored_ok: AtomicUsize,
    reattach_same_address_return_ok: AtomicUsize,
    reattach_stale_lower_active: AtomicUsize,
    reattach_stale_higher_active: AtomicUsize,
    reattach_stale_detached_read: AtomicUsize,
    reattach_stale_detached_stored: AtomicUsize,
    reattach_terminal_ended_refused: AtomicUsize,
    reattach_terminal_revoked_refused: AtomicUsize,
    end_active_reattached_settled: AtomicUsize,
    end_detached_noop: AtomicUsize,
    end_already_settled: AtomicUsize,
    revoke_detached_settled: AtomicUsize,
    revoke_already_settled: AtomicUsize,
}

fn bump(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::Relaxed);
}

impl ReattachReach {
    fn rows(&self) -> [(&'static str, &AtomicUsize); 21] {
        [
            ("register_initial_ok", &self.register_initial_ok),
            ("crash_recovery_g1_ok", &self.crash_recovery_g1_ok),
            (
                "crash_recovery_post_return_refused",
                &self.crash_recovery_post_return_refused,
            ),
            ("confirm_secret_ok", &self.confirm_secret_ok),
            ("reattach_missing_refused", &self.reattach_missing_refused),
            (
                "reattach_active_unconfirmed_ok",
                &self.reattach_active_unconfirmed_ok,
            ),
            (
                "reattach_active_confirmed_ok",
                &self.reattach_active_confirmed_ok,
            ),
            ("reattach_detached_read_ok", &self.reattach_detached_read_ok),
            (
                "reattach_detached_stored_ok",
                &self.reattach_detached_stored_ok,
            ),
            (
                "reattach_same_address_return_ok",
                &self.reattach_same_address_return_ok,
            ),
            (
                "reattach_stale_lower_active",
                &self.reattach_stale_lower_active,
            ),
            (
                "reattach_stale_higher_active",
                &self.reattach_stale_higher_active,
            ),
            (
                "reattach_stale_detached_read",
                &self.reattach_stale_detached_read,
            ),
            (
                "reattach_stale_detached_stored",
                &self.reattach_stale_detached_stored,
            ),
            (
                "reattach_terminal_ended_refused",
                &self.reattach_terminal_ended_refused,
            ),
            (
                "reattach_terminal_revoked_refused",
                &self.reattach_terminal_revoked_refused,
            ),
            (
                "end_active_reattached_settled",
                &self.end_active_reattached_settled,
            ),
            ("end_detached_noop", &self.end_detached_noop),
            ("end_already_settled", &self.end_already_settled),
            ("revoke_detached_settled", &self.revoke_detached_settled),
            ("revoke_already_settled", &self.revoke_already_settled),
        ]
    }

    fn report_and_assert_all_hit(&self, cases: u64) {
        let line: Vec<String> = self
            .rows()
            .into_iter()
            .map(|(k, v)| format!("{k}={}", v.load(Ordering::Relaxed)))
            .collect();
        eprintln!("reattach-campaign cases={cases} {}", line.join(" "));
        for (label, counter) in self.rows() {
            assert!(
                counter.load(Ordering::Relaxed) > 0,
                "Hegel reattach campaign missed cell {label} across {cases} sequences"
            );
        }
    }
}

fn gen_val(value: u64) -> AttachmentGeneration {
    AttachmentGeneration::try_from(value).unwrap()
}

fn settlement_at(cause: &EndedSessionCause, at: i64) -> SessionSettlement {
    let time: SessionTime = when(at)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
        .try_into()
        .unwrap();
    SessionSettlement::Ended {
        cause: cause.clone(),
        time,
    }
}

impl OracleState {
    fn effective(&self, ended: Option<i64>) -> Self {
        match (self, ended) {
            (Self::Active(s) | Self::Detached(s, _), Some(at)) => {
                Self::Detached(*s, at.max(s.registered_at))
            }
            (Self::Missing, _)
            | (Self::Active(_), None)
            | (Self::Detached(_, _), None)
            | (Self::Ended(_, _, _), _) => self.clone(),
        }
    }

    fn current_generation(&self) -> u64 {
        match self {
            Self::Missing => 1,
            Self::Active(s) | Self::Detached(s, _) | Self::Ended(s, _, _) => s.generation,
        }
    }

    fn apply(
        &mut self,
        action: Action,
        now: i64,
        ended: Option<i64>,
        visited_addrs: &mut u8,
        reach: &ReattachReach,
    ) -> Option<(SessionReceipt, bool)> {
        let stored_detached = matches!(self, Self::Detached(_, _));
        let eff = self.effective(ended);
        let mut reattached = false;
        let receipt = match action {
            Action::Initial { secret } | Action::Recovery { secret } => {
                let recovering = matches!(action, Action::Recovery { .. });
                let id = if recovering { OTHER_SESSION } else { SESSION };
                match eff {
                    Self::Missing => {
                        *self = Self::Active(OracleSession {
                            id,
                            attachment: Slot::LaunchA,
                            generation: 1,
                            secret,
                            confirmed: false,
                            registered_at: now,
                        });
                        *visited_addrs |= Slot::LaunchA.address_bit();
                        bump(&reach.register_initial_ok);
                        SessionReceipt::Register(RegisterFleetSessionReply::Registered {
                            central_session_id: id.parse().unwrap(),
                            address: Slot::LaunchA.address(),
                            secret: SessionSecret::from_bytes(&[secret; 32]),
                        })
                    }
                    Self::Active(s)
                        if recovering
                            && s.generation == 1
                            && s.attachment == Slot::LaunchA
                            && !s.confirmed =>
                    {
                        *self = Self::Active(OracleSession { secret, ..s });
                        bump(&reach.crash_recovery_g1_ok);
                        SessionReceipt::Register(RegisterFleetSessionReply::Registered {
                            central_session_id: s.id.parse().unwrap(),
                            address: s.attachment.address(),
                            secret: SessionSecret::from_bytes(&[secret; 32]),
                        })
                    }
                    Self::Active(s) => {
                        if recovering
                            && s.generation > 1
                            && s.attachment == Slot::LaunchA
                            && !s.confirmed
                        {
                            bump(&reach.crash_recovery_post_return_refused);
                        }
                        already_registered()
                    }
                    Self::Detached(_, _) => already_registered(),
                    Self::Ended(_, _, _) => address_ended(),
                }
            }
            Action::Confirm => match eff {
                Self::Active(s) => {
                    *self = Self::Active(OracleSession {
                        confirmed: true,
                        ..s
                    });
                    bump(&reach.confirm_secret_ok);
                    SessionReceipt::SecretConfirmed
                }
                Self::Missing | Self::Detached(_, _) | Self::Ended(_, _, _) => return None,
            },
            Action::Reattach {
                target,
                expected_generation,
                secret,
            } => match eff {
                Self::Missing => {
                    bump(&reach.reattach_missing_refused);
                    return None;
                }
                Self::Ended(_, cause, _) => {
                    match cause {
                        EndedSessionCause::Revoked {} => {
                            bump(&reach.reattach_terminal_revoked_refused);
                        }
                        EndedSessionCause::GivenUp {}
                        | EndedSessionCause::EndedForGood {}
                        | EndedSessionCause::MachineRevoked {} => {
                            bump(&reach.reattach_terminal_ended_refused);
                        }
                    }
                    SessionReceipt::Reattach(ReattachSessionReply::Refused {
                        reason: ReattachSessionRefusal::SessionEnded {},
                    })
                }
                Self::Active(s) | Self::Detached(s, _) => {
                    let eff_detached = matches!(eff, Self::Detached(_, _));
                    if s.generation != expected_generation {
                        match (
                            eff_detached,
                            stored_detached,
                            expected_generation < s.generation,
                        ) {
                            (true, true, _) => bump(&reach.reattach_stale_detached_stored),
                            (true, false, _) => bump(&reach.reattach_stale_detached_read),
                            (false, _, true) => bump(&reach.reattach_stale_lower_active),
                            (false, _, false) => bump(&reach.reattach_stale_higher_active),
                        }
                        SessionReceipt::Reattach(ReattachSessionReply::Refused {
                            reason: ReattachSessionRefusal::StaleAttachmentGeneration {},
                        })
                    } else {
                        let next_gen = s.generation + 1;
                        let same_addr_return = target.address_bit() != s.attachment.address_bit()
                            && (*visited_addrs & target.address_bit()) != 0;
                        *visited_addrs |= target.address_bit();
                        match (eff_detached, stored_detached, s.confirmed) {
                            (true, true, _) => bump(&reach.reattach_detached_stored_ok),
                            (true, false, _) => bump(&reach.reattach_detached_read_ok),
                            (false, _, true) => bump(&reach.reattach_active_confirmed_ok),
                            (false, _, false) => bump(&reach.reattach_active_unconfirmed_ok),
                        }
                        if same_addr_return {
                            assert!(
                                next_gen >= 3,
                                "same-address return must advance to gen >= 3"
                            );
                            bump(&reach.reattach_same_address_return_ok);
                        }
                        *self = Self::Active(OracleSession {
                            attachment: target,
                            generation: next_gen,
                            secret,
                            confirmed: false,
                            ..s
                        });
                        reattached = true;
                        SessionReceipt::Reattach(ReattachSessionReply::Reattached {
                            central_session_id: s.id.parse().unwrap(),
                            address: target.address(),
                            enrollment_id: target.enrollment_id(),
                            attachment_generation: gen_val(next_gen),
                            secret: SessionSecret::from_bytes(&[secret; 32]),
                        })
                    }
                }
            },
            Action::End => SessionReceipt::End(match eff {
                Self::Missing => EndFleetSessionReply::NoSuchSession {},
                Self::Detached(_, _) => {
                    bump(&reach.end_detached_noop);
                    EndFleetSessionReply::NoSuchSession {}
                }
                Self::Active(s) => {
                    let cause = EndedSessionCause::GivenUp {};
                    let at = now.max(s.registered_at);
                    if s.generation >= 2 {
                        bump(&reach.end_active_reattached_settled);
                    }
                    *self = Self::Ended(s, cause.clone(), at);
                    EndFleetSessionReply::Settled {
                        central_session_id: s.id.parse().unwrap(),
                        address: s.attachment.address(),
                        settlement: settlement_at(&cause, at),
                    }
                }
                Self::Ended(s, cause, at) => {
                    bump(&reach.end_already_settled);
                    EndFleetSessionReply::AlreadySettled {
                        central_session_id: s.id.parse().unwrap(),
                        address: s.attachment.address(),
                        settlement: settlement_at(&cause, at),
                    }
                }
            }),
            Action::Revoke => SessionReceipt::Revoke(match eff {
                Self::Missing => RevokeSessionReply::NoSuchSession {},
                Self::Active(s) | Self::Detached(s, _) => {
                    if matches!(eff, Self::Detached(_, _)) {
                        bump(&reach.revoke_detached_settled);
                    }
                    let cause = EndedSessionCause::Revoked {};
                    let at = now.max(s.registered_at);
                    *self = Self::Ended(s, cause.clone(), at);
                    RevokeSessionReply::Settled {
                        session_id: s.id.parse().unwrap(),
                        machine_id: s.attachment.machine_id(),
                        settlement: settlement_at(&cause, at),
                    }
                }
                Self::Ended(_, cause, at) => {
                    bump(&reach.revoke_already_settled);
                    RevokeSessionReply::AlreadySettled {
                        settlement: settlement_at(&cause, at),
                    }
                }
            }),
        };
        Some((receipt, reattached))
    }

    fn observe(state: &SessionState) -> Self {
        let reg = |s: &RegisteredSession| OracleSession {
            id: [SESSION, OTHER_SESSION]
                .into_iter()
                .find(|id| s.launch.session_id.as_str() == *id)
                .unwrap(),
            attachment: Slot::observe(&s.attachment),
            generation: s.attachment.generation.get(),
            secret: (0..=15_u8)
                .find(|b| s.secret_hash.matches(&SessionSecret::from_bytes(&[*b; 32])))
                .unwrap(),
            confirmed: s.binding == SecretBindingState::Confirmed,
            registered_at: s.registered_at.timestamp_millis(),
        };
        match state {
            SessionState::Missing => Self::Missing,
            SessionState::Closed { .. }
            | SessionState::Detached {
                closed_at: Some(_), ..
            } => panic!("no close in this campaign"),
            SessionState::Active(s) => Self::Active(reg(s)),
            SessionState::Detached {
                session,
                detached_at,
                closed_at: None,
            } => Self::Detached(reg(session), detached_at.timestamp_millis()),
            SessionState::Ended { session, cause, at } => {
                Self::Ended(reg(session), cause.clone(), at.timestamp_millis())
            }
        }
    }
}

impl Action {
    fn event(self) -> SessionEvent {
        match self {
            Self::Initial { secret } => initial(secret),
            Self::Recovery { secret } => recovery(secret),
            Self::Confirm => SessionEvent::ConfirmSecret,
            Self::Reattach {
                target,
                expected_generation,
                secret,
            } => SessionEvent::Reattach {
                target_machine_id: target.machine_id(),
                target_enrollment_id: target.enrollment_id(),
                target_agent_session_id: target.agent_session_id(),
                expected_generation: gen_val(expected_generation),
                candidate_secret: SessionSecret::from_bytes(&[secret; 32]),
            },
            Self::End => end(),
            Self::Revoke => SessionEvent::Revoke,
        }
    }
}

struct StepCheck<'a> {
    before: &'a SessionState,
    apply: &'a SessionApply,
    next: &'a SessionState,
    enrollment_end: Option<i64>,
    reattached_ok: bool,
    before_secret: Option<u8>,
    action: Action,
}

fn assert_post_step_invariants(
    check: StepCheck<'_>,
    initial_launch: &mut Option<SessionLaunch>,
    initial_registered_at: &mut Option<EngineTime>,
) {
    let edge = Transition {
        from: check.before.state_tag(),
        event: check.apply.event_tag(),
        to: check.next.state_tag(),
        terminal: check.next.is_terminal(),
    };
    assert!(
        SessionLifecycle::transitions().contains(&edge),
        "undeclared edge {edge:?}"
    );
    if check.before.is_terminal() {
        assert!(check.next.is_terminal() && check.next == check.before);
    }
    let Some(s) = check.next.session() else {
        return;
    };
    let launch = initial_launch.get_or_insert_with(|| s.launch.clone());
    let registered_at = *initial_registered_at.get_or_insert(s.registered_at);
    assert_eq!(&s.launch, launch, "immutable launch/owner facts changed");
    assert_eq!(s.registered_at, registered_at);
    if check.reattached_ok {
        let prev = check.before.session().unwrap();
        assert_eq!(
            s.attachment.generation,
            prev.attachment.generation.next().unwrap()
        );
        assert_eq!(s.binding, SecretBindingState::Unconfirmed);
        if let Action::Reattach { secret, .. } = check.action
            && check.before_secret != Some(secret)
        {
            assert_ne!(s.secret_hash, prev.secret_hash);
            if let Some(old) = check.before_secret {
                assert!(
                    !s.secret_hash
                        .matches(&SessionSecret::from_bytes(&[old; 32]))
                );
            }
        }
    }
    let eff = check.next.read_at(check.enrollment_end.map(when));
    let record = RegisteredSessionRecord::from_effective_state(eff.clone()).unwrap();
    assert_eq!(record.session_id, launch.session_id);
    assert_eq!(record.workspace_id, launch.workspace_id);
    assert_eq!(record.agent_program, launch.agent_program);
    assert_eq!(record.kind, launch.kind);
    assert_eq!(record.creator, launch.creator);
    assert_eq!(record.registered_at, registered_at);
    assert_eq!(record.address, s.attachment.address());
    assert_eq!(record.enrollment_id, s.attachment.enrollment_id);
    assert_eq!(record.attachment_generation, s.attachment.generation);
    match (&eff, &record.state) {
        (SessionState::Active(_), RegisteredSessionState::Active {}) => {}
        (SessionState::Detached { detached_at, .. }, RegisteredSessionState::Detached { at }) => {
            assert_eq!(at, detached_at)
        }
        (
            SessionState::Ended { cause, at, .. },
            RegisteredSessionState::Ended { cause: pc, at: pat },
        ) => {
            assert_eq!(pc, cause);
            assert_eq!(pat, at);
        }
        other => panic!("mismatched projected state: {other:?}"),
    }
}

#[test]
fn hegel_reattachment_histories_match_independent_oracle() {
    let reach = ReattachReach::default();

    hegel::Hegel::new(|case: hegel::TestCase| {
        let mut oracle = OracleState::Missing;
        let mut state = SessionState::Missing;
        let mut enrollment_end: Option<i64> = None;
        let mut visited_addrs: u8 = 0;
        let mut initial_launch: Option<SessionLaunch> = None;
        let mut initial_registered_at: Option<EngineTime> = None;
        let mut now = 0_i64;

        for _ in 0..case.draw(gs::integers::<u8>().min_value(14).max_value(36)) {
            now = (now + i64::from(case.draw(gs::integers::<i8>().min_value(-2).max_value(4))))
                .max(0);
            if matches!(oracle, OracleState::Active(_))
                && enrollment_end.is_none()
                && case.draw(gs::integers::<u8>().max_value(5)) == 0
            {
                enrollment_end = Some(now);
            }
            if let Some(ended_at) = enrollment_end
                && matches!(state, SessionState::Active(_))
                && case.draw(gs::booleans())
            {
                state = state.read_at(Some(when(ended_at)));
                if let OracleState::Active(s) = oracle {
                    oracle = OracleState::Detached(s, ended_at.max(s.registered_at));
                }
            }

            let secret = case.draw(gs::integers::<u8>().max_value(15));
            let action = match case.draw(gs::integers::<u8>().max_value(10)) {
                0 => Action::Initial { secret },
                1 => Action::Recovery { secret },
                2 => Action::Confirm,
                3..=7 => {
                    let cur = oracle.current_generation();
                    let expected_generation = match case.draw(gs::integers::<u8>().max_value(4)) {
                        0..=2 => cur,
                        3 => cur.saturating_sub(1).max(1),
                        _ => cur + 1,
                    };
                    Action::Reattach {
                        target: Slot::from_draw(case.draw(gs::integers::<u8>().max_value(3))),
                        expected_generation,
                        secret,
                    }
                }
                8 | 9 => Action::End,
                _ => Action::Revoke,
            };

            let before_secret = match &oracle {
                OracleState::Missing => None,
                OracleState::Active(s)
                | OracleState::Detached(s, _)
                | OracleState::Ended(s, _, _) => Some(s.secret),
            };
            let apply = SessionApply {
                event: action.event(),
                enrollment_ended_at: enrollment_end.map(when),
            };
            let expected = oracle.apply(action, now, enrollment_end, &mut visited_addrs, &reach);
            let result = SessionLifecycle::transition(
                &state,
                apply.clone(),
                &mut Context {
                    now: when(now),
                    ids: &mut NoIds,
                },
            );
            match (expected, result) {
                (None, Err(TransitionError::Domain(SessionMachineRefusal::ContradictoryState))) => {
                }
                (Some((expected_receipt, reattached_ok)), Ok((next, receipts))) => {
                    assert_eq!(receipts, vec![expected_receipt.clone()], "{action:?}");
                    assert_eq!(OracleState::observe(&next), oracle, "after {action:?}");
                    if matches!(
                        expected_receipt,
                        SessionReceipt::Reattach(ReattachSessionReply::Refused { .. })
                    ) {
                        assert_eq!(next, state, "refused reattach mutated snapshot");
                    }
                    if reattached_ok {
                        enrollment_end = None;
                    }
                    assert_post_step_invariants(
                        StepCheck {
                            before: &state,
                            apply: &apply,
                            next: &next,
                            enrollment_end,
                            reattached_ok,
                            before_secret,
                            action,
                        },
                        &mut initial_launch,
                        &mut initial_registered_at,
                    );
                    state = next;
                }
                (expected, result) => panic!("{action:?}: expected {expected:?}, got {result:?}"),
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(CAMPAIGN_CASES))
    .run();

    reach.report_and_assert_all_hit(CAMPAIGN_CASES);
}

#[test]
fn reattach_refuses_generation_ceiling_overflow() {
    let (mut state, _) = step(&SessionState::Missing, initial(1), 1, None);
    let SessionState::Active(ref mut session) = state else {
        panic!("expected active session");
    };
    session.attachment.generation = gen_val(AttachmentGeneration::MAX);
    let result = SessionLifecycle::transition(
        &state,
        SessionApply {
            event: Action::Reattach {
                target: Slot::HostB,
                expected_generation: AttachmentGeneration::MAX,
                secret: 9,
            }
            .event(),
            enrollment_ended_at: None,
        },
        &mut Context {
            now: when(20),
            ids: &mut NoIds,
        },
    );
    assert_eq!(
        result,
        Err(TransitionError::Domain(
            SessionMachineRefusal::ContradictoryState
        ))
    );
}
