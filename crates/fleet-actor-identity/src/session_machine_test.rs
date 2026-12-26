use central_engine_model::{Context, EngineTime, IdSource, Machine, StateTag, check_transitions};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndedSessionCause, EnrollmentId, HarnessKind, RegisterFleetSessionReply,
    RegisterMode, RouterEndCause, SessionKind, SessionSecret, SessionSettlement,
};
use workspace_ids::SessionRef;

use crate::{
    RecordedSessionCreator, RevokeSessionReply, SecretBindingState, SessionApply, SessionEvent,
    SessionLaunch, SessionLifecycle, SessionReceipt, SessionState,
};

struct NoIds;
impl IdSource for NoIds {
    fn next_id(&mut self) -> uuid::Uuid {
        panic!("the machine receives its ID before evaluation")
    }
}

fn when(millis: i64) -> EngineTime {
    EngineTime::from_timestamp_millis(millis).unwrap()
}

const SESSION: &str = "019ac1b0-0000-7000-8000-000000000002";
const OTHER_SESSION: &str = "019ac1b0-0000-7000-8000-000000000009";

fn launch(session_id: &str) -> SessionLaunch {
    SessionLaunch {
        session_id: session_id.parse().unwrap(),
        machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
        enrollment_id: EnrollmentId::try_from("019ac1b0-0000-7000-8000-000000000004".to_owned())
            .unwrap(),
        agent_session_id: "agent-session".parse().unwrap(),
        workspace_id: "019ac1b0-0000-7000-8000-000000000005".parse().unwrap(),
        creator: RecordedSessionCreator::Operator,
        agent_program: HarnessKind::Codex,
        kind: SessionKind::Ordinary {},
    }
}

fn register(candidate: &str, mode: RegisterMode, secret: u8) -> SessionEvent {
    SessionEvent::Register {
        launch: launch(candidate),
        mode,
        candidate_secret: SessionSecret::from_bytes(&[secret; 32]),
    }
}

fn initial(secret: u8) -> SessionEvent {
    register(SESSION, RegisterMode::Initial {}, secret)
}

fn recovery(secret: u8) -> SessionEvent {
    register(OTHER_SESSION, RegisterMode::CrashRecovery {}, secret)
}

fn end() -> SessionEvent {
    SessionEvent::End {
        cause: RouterEndCause::GivenUp {},
    }
}

fn step(
    state: &SessionState,
    event: SessionEvent,
    at: i64,
    ended: Option<i64>,
) -> (SessionState, SessionReceipt) {
    let (next, mut receipts) = SessionLifecycle::transition(
        state,
        SessionApply {
            event,
            enrollment_ended_at: ended.map(when),
        },
        &mut Context {
            now: when(at),
            ids: &mut NoIds,
        },
    )
    .unwrap();
    assert_eq!(receipts.len(), 1);
    (next, receipts.pop().unwrap())
}

fn registered(secret: u8) -> SessionReceipt {
    SessionReceipt::Register(RegisterFleetSessionReply::Registered {
        central_session_id: SESSION.parse().unwrap(),
        address: expected_address(),
        secret: SessionSecret::from_bytes(&[secret; 32]),
    })
}

fn expected_address() -> SessionRef {
    SessionRef {
        machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
        session_id: "agent-session".parse().unwrap(),
    }
}

fn already_registered() -> SessionReceipt {
    SessionReceipt::Register(RegisterFleetSessionReply::AlreadyRegistered {})
}

fn address_ended() -> SessionReceipt {
    SessionReceipt::Register(RegisterFleetSessionReply::AddressEnded {})
}

fn binding(state: &SessionState) -> SecretBindingState {
    state.session().unwrap().binding
}

#[test]
fn a_new_address_registers_unconfirmed_and_any_second_initial_register_changes_nothing() {
    // Act
    let (active, first) = step(&SessionState::Missing, initial(1), 1, None);
    let (again, second) = step(&active, initial(2), 2, None);

    // Assert
    assert_eq!(first, registered(1));
    assert_eq!(binding(&active), SecretBindingState::Unconfirmed);
    assert_eq!(active.session().unwrap().registered_at, when(1));
    assert_eq!((again, second), (active, already_registered()));
}

#[test]
fn crash_recovery_rotates_only_an_unconfirmed_secret_of_the_same_launch() {
    // Arrange
    let (active, _) = step(&SessionState::Missing, initial(1), 1, None);

    // Act: the same launch under a fresh candidate id keeps the first id.
    let (rotated, answer) = step(&active, recovery(2), 2, None);
    let mut other_workspace = launch(OTHER_SESSION);
    other_workspace.workspace_id = "019ac1b0-0000-7000-8000-000000000006".parse().unwrap();
    let mismatched = SessionEvent::Register {
        launch: other_workspace,
        mode: RegisterMode::CrashRecovery {},
        candidate_secret: SessionSecret::from_bytes(&[3; 32]),
    };
    let (unchanged, refused) = step(&rotated, mismatched, 3, None);
    let (confirmed, _) = step(&rotated, SessionEvent::ConfirmSecret, 4, None);
    let after_use = step(&confirmed, recovery(5), 5, None);

    // Assert
    assert_eq!(answer, registered(2));
    assert!(
        rotated
            .session()
            .unwrap()
            .secret_hash
            .matches(&SessionSecret::from_bytes(&[2; 32]))
    );
    assert_eq!(binding(&rotated), SecretBindingState::Unconfirmed);
    assert_eq!((unchanged, refused), (rotated, already_registered()));
    assert_eq!(binding(&confirmed), SecretBindingState::Confirmed);
    assert_eq!(after_use, (confirmed, already_registered()));
}

#[test]
fn an_end_of_an_unknown_address_writes_nothing_and_a_repeat_end_repeats_its_settlement() {
    // Act
    let unknown = step(&SessionState::Missing, end(), 1, None);
    let (active, _) = step(&SessionState::Missing, initial(1), 1, None);
    let (ended, first) = step(&active, end(), 2, None);
    let (still_ended, repeat) = step(&ended, end(), 9, None);
    let late_register = step(&ended, recovery(4), 10, None);

    // Assert
    assert_eq!(
        unknown,
        (
            SessionState::Missing,
            SessionReceipt::End(EndFleetSessionReply::NoSuchSession {})
        )
    );
    let settlement = SessionSettlement::Ended {
        cause: EndedSessionCause::GivenUp {},
        time: "1970-01-01T00:00:00.002Z".to_owned().try_into().unwrap(),
    };
    assert_eq!(
        first,
        SessionReceipt::End(EndFleetSessionReply::Settled {
            central_session_id: SESSION.parse().unwrap(),
            address: expected_address(),
            settlement: settlement.clone(),
        })
    );
    assert_eq!(still_ended, ended);
    assert_eq!(
        repeat,
        SessionReceipt::End(EndFleetSessionReply::AlreadySettled {
            central_session_id: SESSION.parse().unwrap(),
            address: expected_address(),
            settlement,
        })
    );
    assert_eq!(late_register, (ended, address_ended()));
}

#[test]
fn a_detached_session_on_an_ended_enrollment_answers_already_registered_and_changes_nothing() {
    // Arrange: stored active, read detached because its enrollment ended at 5.
    let (active, _) = step(&SessionState::Missing, initial(1), 1, None);

    // Act
    let after_initial = step(&active, initial(2), 9, Some(5));
    let after_recovery = step(&active, recovery(3), 9, Some(5));

    // Assert: enrollment loss detaches without terminally ending the address.
    assert_eq!(after_initial, (active.clone(), already_registered()));
    assert_eq!(after_recovery, (active, already_registered()));
}

#[test]
fn a_first_settlement_after_the_clock_moved_back_ends_at_the_registration() {
    // Arrange: registered at 60_000; central's clock then reads 0.
    let (active, _) = step(&SessionState::Missing, initial(1), 60_000, None);
    let at_registration = SessionSettlement::Ended {
        cause: EndedSessionCause::GivenUp {},
        time: "1970-01-01T00:01:00.000Z".to_owned().try_into().unwrap(),
    };

    // Act
    let (ended, answer) = step(&active, end(), 0, None);
    let (revoked, revoke_answer) = step(&active, SessionEvent::Revoke, 0, None);
    let enrollment_detached = active.read_at(Some(when(0)));

    // Assert: no ending or detachment is earlier than the registration.
    assert_eq!(
        answer,
        SessionReceipt::End(EndFleetSessionReply::Settled {
            central_session_id: SESSION.parse().unwrap(),
            address: expected_address(),
            settlement: at_registration,
        })
    );
    for state in [ended, revoked] {
        let SessionState::Ended { at, .. } = state else {
            panic!("the session must read ended");
        };
        assert_eq!(at, when(60_000));
    }
    let SessionState::Detached { detached_at, .. } = enrollment_detached else {
        panic!("enrollment end must read detached");
    };
    assert_eq!(detached_at, when(60_000));
    assert!(matches!(
        revoke_answer,
        SessionReceipt::Revoke(RevokeSessionReply::Settled { .. })
    ));
}

#[test]
fn an_ended_enrollment_detaches_its_session_for_reattach_or_owner_revoke() {
    // Arrange
    let (active, _) = step(&SessionState::Missing, initial(1), 1, None);
    let reattach_event = SessionEvent::Reattach {
        target_machine_id: "019ac1b0-0000-7000-8000-000000000009".parse().unwrap(),
        target_enrollment_id: "019ac1b0-0000-7000-8000-00000000000a"
            .to_owned()
            .try_into()
            .unwrap(),
        target_agent_session_id: "agent-moved".parse().unwrap(),
        expected_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
        candidate_secret: SessionSecret::from_bytes(&[7; 32]),
    };

    // Act
    let (after_end, end_answer) = step(&active, end(), 9, Some(5));
    let (revoked, revoke_answer) = step(&active, SessionEvent::Revoke, 9, Some(5));
    let (reattached, reattach_answer) = step(&active, reattach_event, 9, Some(5));

    // Assert: enrollment loss detaches; old End is a no-op, Owner revoke is terminal, Reattach recovers.
    assert_eq!(after_end, active);
    assert_eq!(
        end_answer,
        SessionReceipt::End(EndFleetSessionReply::NoSuchSession {})
    );
    let owner_revoked = SessionSettlement::Ended {
        cause: EndedSessionCause::Revoked {},
        time: "1970-01-01T00:00:00.009Z".to_owned().try_into().unwrap(),
    };
    assert_eq!(revoked.state_tag(), "ended");
    assert_eq!(
        revoke_answer,
        SessionReceipt::Revoke(RevokeSessionReply::Settled {
            session_id: SESSION.parse().unwrap(),
            machine_id: "019ac1b0-0000-7000-8000-000000000003".parse().unwrap(),
            settlement: owner_revoked,
        })
    );
    assert_eq!(reattached.state_tag(), "active");
    assert!(matches!(
        reattach_answer,
        SessionReceipt::Reattach(fleet_identity_protocol::ReattachSessionReply::Reattached {
            attachment_generation,
            ..
        }) if attachment_generation == fleet_identity_protocol::AttachmentGeneration::try_from(2_u64).unwrap()
    ));
}

#[test]
fn samples_witness_each_declared_transition_and_only_declared_transitions() {
    let (active, _) = step(&SessionState::Missing, initial(1), 1, None);
    let (confirmed, _) = step(&active, SessionEvent::ConfirmSecret, 2, None);
    let detached = active.read_at(Some(when(2)));
    let (ended, _) = step(&active, end(), 2, None);
    let reattach_gen = |generation: u64| SessionEvent::Reattach {
        target_machine_id: "019ac1b0-0000-7000-8000-000000000009".parse().unwrap(),
        target_enrollment_id: "019ac1b0-0000-7000-8000-00000000000a"
            .to_owned()
            .try_into()
            .unwrap(),
        target_agent_session_id: "agent-moved".parse().unwrap(),
        expected_generation: fleet_identity_protocol::AttachmentGeneration::try_from(generation)
            .unwrap(),
        candidate_secret: SessionSecret::from_bytes(&[9; 32]),
    };
    let (closed, _) = step(&active, SessionEvent::Close, 2, None);
    let events = [
        SessionEvent::Close,
        SessionEvent::Reopen,
        initial(1),
        recovery(2),
        reattach_gen(1),
        reattach_gen(2),
        end(),
        SessionEvent::Revoke,
    ];
    let mut cases = Vec::new();
    for state in [
        SessionState::Missing,
        active.clone(),
        confirmed,
        closed.read_at(Some(when(3))),
        closed,
        detached,
        ended,
    ] {
        for enrollment_ended_at in [None, Some(when(3))] {
            cases.extend(events.iter().cloned().map(|event| {
                (
                    state.clone(),
                    SessionApply {
                        event,
                        enrollment_ended_at,
                    },
                )
            }));
        }
    }
    cases.push((
        active,
        SessionApply {
            event: SessionEvent::ConfirmSecret,
            enrollment_ended_at: None,
        },
    ));
    check_transitions::<SessionLifecycle>(
        cases,
        &mut Context {
            now: when(4),
            ids: &mut NoIds,
        },
    )
    .unwrap();
}

#[path = "session_ledger_test.rs"]
mod session_ledger;

#[path = "session_reattach_campaign_test.rs"]
mod session_reattach_campaign;

#[test]
fn close_preserves_history_and_secret_until_reopen_but_end_is_final() {
    use fleet_identity_protocol::{CloseFleetSessionReply, ReopenFleetSessionReply};
    let (active, _) = step(&SessionState::Missing, initial(1), 5, None);
    let (closed, first) = step(&active, SessionEvent::Close, 3, None);
    let (again, repeat) = step(&closed, SessionEvent::Close, 8, None);
    assert_eq!(closed, again);
    assert!(
        matches!(first, SessionReceipt::Close(CloseFleetSessionReply::Closed { closed_at, .. }) if closed_at.as_str()=="1970-01-01T00:00:00.005Z")
    );
    assert!(
        matches!(repeat, SessionReceipt::Close(CloseFleetSessionReply::AlreadyClosed { closed_at, .. }) if closed_at.as_str()=="1970-01-01T00:00:00.005Z")
    );
    assert_eq!(
        step(&closed, recovery(2), 9, None),
        (closed.clone(), already_registered())
    );
    assert_eq!(step(&closed, SessionEvent::Reopen, 10, None).0, active);
    let (ended, _) = step(
        &closed,
        SessionEvent::End {
            cause: RouterEndCause::EndedForGood {},
        },
        11,
        None,
    );
    let (sealed, reply) = step(&ended, SessionEvent::Reopen, 12, None);
    assert_eq!(sealed, ended);
    assert!(matches!(
        reply,
        SessionReceipt::Reopen(ReopenFleetSessionReply::SessionEnded { .. })
    ));
}

#[path = "saved_lifecycle_test.rs"]
mod saved_lifecycle;
