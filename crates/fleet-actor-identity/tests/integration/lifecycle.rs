//! Register, end and ended-since on real SQLite storage (D57, D95, D103 B).
use central_storage::{CorruptReason, StoreFailure};
use fleet_actor_identity::{SessionCallOutcome, SessionServiceError};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionCause,
    EndedSessionsCursor, EndedSessionsSince, EnrollmentId, PresentedSessionSecret,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionSettlement,
};
use workspace_ids::{CentralSessionId, SessionRef};

use super::fixtures::{
    Operation, Receipt, SessionStoreFixture, answered_register, id, presented, register,
    registered, secret, workspace,
};
use super::session_requests::fixture_address;

pub(super) fn end_by_address(agent_session: &str) -> Operation {
    Operation::End(EndFleetSession {
        target: EndSessionTarget::Address {
            agent_session_id: agent_session.parse().unwrap(),
        },
        cause: RouterEndCause::EndedForGood {},
    })
}

pub(super) fn end_by_id(session_id: &CentralSessionId) -> Operation {
    Operation::End(EndFleetSession {
        target: EndSessionTarget::CentralId {
            session_id: session_id.clone(),
            attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
        },
        cause: RouterEndCause::GivenUp {},
    })
}

pub(super) fn ended_since(since: &str, after: Option<&CentralSessionId>, limit: u8) -> Operation {
    Operation::EndedSince(EndedSessionsSince {
        since: since.to_owned().try_into().unwrap(),
        after: after.cloned(),
        limit: limit.try_into().unwrap(),
    })
}

fn crash_recovery(agent_session: &str) -> Operation {
    let mut request = register(agent_session);
    request.mode = RegisterMode::CrashRecovery {};
    Operation::Register(request)
}

async fn sessions_stored(store: &SessionStoreFixture) -> i64 {
    store
        .count("SELECT COUNT(*) FROM actor_machine_sessions")
        .await
}

#[tokio::test]
async fn one_register_per_address_then_end_by_address_repeats_the_same_settlement() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;

    // Act
    let (session_id, _) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let second = store
        .apply(Operation::Register(register("agent-a")), 1)
        .await
        .unwrap();
    let ended = store.apply(end_by_address("agent-a"), 2).await.unwrap();
    let repeated = store.apply(end_by_id(&session_id), 9).await.unwrap();
    let late = store
        .apply(Operation::Register(register("agent-a")), 10)
        .await
        .unwrap();

    // Assert
    assert_eq!(
        second,
        answered_register(RegisterFleetSessionReply::AlreadyRegistered {})
    );
    let settlement = SessionSettlement::Ended {
        cause: EndedSessionCause::EndedForGood {},
        time: "2026-11-22T10:00:00.002Z".to_owned().try_into().unwrap(),
    };
    assert_eq!(
        ended,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::Settled {
                central_session_id: session_id.clone(),
                address: fixture_address(&store.caller.machine_id, "agent-a"),
                settlement: settlement.clone(),
            }
        ))
    );
    assert_eq!(
        repeated,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::AlreadySettled {
                central_session_id: session_id,
                address: fixture_address(&store.caller.machine_id, "agent-a"),
                settlement,
            }
        ))
    );
    assert_eq!(
        late,
        answered_register(RegisterFleetSessionReply::AddressEnded {})
    );
    assert_eq!(sessions_stored(&store).await, 1);
    assert_eq!(
        store
            .text("SELECT secret_binding_state FROM actor_machine_sessions")
            .await,
        "unconfirmed"
    );
}

#[tokio::test]
async fn an_end_for_an_address_central_never_registered_writes_nothing() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let actors_before = store.count("SELECT COUNT(*) FROM actor_identities").await;

    // Act
    let unseen = store
        .apply(end_by_address("never-registered"), 0)
        .await
        .unwrap();
    let unseen_id = store
        .apply(end_by_id(&id(999).parse().unwrap()), 0)
        .await
        .unwrap();
    let later = store
        .apply(Operation::Register(register("never-registered")), 1)
        .await
        .unwrap();

    // Assert: no tombstone is kept, so a later register registers (D103 B).
    for answer in [unseen, unseen_id] {
        assert_eq!(
            answer,
            Receipt::End(SessionCallOutcome::Answered(
                EndFleetSessionReply::NoSuchSession {}
            ))
        );
    }
    assert_eq!(
        store.count("SELECT COUNT(*) FROM actor_identities").await,
        actors_before + 1
    );
    registered(later);
}

#[tokio::test]
async fn ended_since_walks_this_machines_endings_in_settled_order_across_pages() {
    // Arrange: three endings, two at one instant, and one live session.
    let mut store = SessionStoreFixture::new().await;
    let mut ids = Vec::new();
    for (agent, at) in [("first", 0), ("second", 0), ("third", 0), ("live", 0)] {
        ids.push(
            registered(
                store
                    .apply(Operation::Register(register(agent)), at)
                    .await
                    .unwrap(),
            )
            .0,
        );
    }
    store.apply(end_by_address("third"), 5).await.unwrap();
    store.apply(end_by_address("first"), 7).await.unwrap();
    store.apply(end_by_address("second"), 7).await.unwrap();

    // Act
    let first_page = store
        .apply(ended_since("2026-11-22T10:00:00.000Z", None, 2), 9)
        .await
        .unwrap();
    let Receipt::EndedSince(SessionCallOutcome::Answered(first_page)) = first_page else {
        panic!("expected a page, got {first_page:?}");
    };
    let EndedSessionsCursor { since, after } = first_page.next.clone().unwrap();
    let second_page = store
        .apply(ended_since(since.as_str(), Some(&after), 2), 9)
        .await
        .unwrap();
    let later = store
        .apply(ended_since("2026-11-22T10:00:00.008Z", None, 100), 9)
        .await
        .unwrap();

    // Assert
    let Receipt::EndedSince(SessionCallOutcome::Answered(second_page)) = second_page else {
        panic!("expected a page");
    };
    let walked: Vec<_> = first_page
        .sessions
        .iter()
        .chain(&second_page.sessions)
        .map(|ended| ended.agent_session_id.as_str().to_owned())
        .collect();
    let (lower, higher) = if ids[0] < ids[1] {
        ("first", "second")
    } else {
        ("second", "first")
    };
    assert_eq!(walked, ["third", lower, higher]);
    assert_eq!(second_page.next, None);
    let Receipt::EndedSince(SessionCallOutcome::Answered(later)) = later else {
        panic!("expected a page");
    };
    assert!(later.sessions.is_empty());
}

#[tokio::test]
async fn another_machine_reaches_none_of_this_machines_sessions() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (session_id, _) = registered(
        store
            .apply(Operation::Register(register("shared-name")), 0)
            .await
            .unwrap(),
    );
    store.apply(end_by_address("shared-name"), 1).await.unwrap();
    let mine = store.caller.machine_id.clone();
    let other_machine = id(40).parse().unwrap();
    let other_enrollment = EnrollmentId::try_from(id(41)).unwrap();
    store
        .add_machine(&other_machine, &other_enrollment, 42)
        .await;
    store.caller.machine_id = other_machine;
    store.caller.enrollment_id = other_enrollment;

    // Act
    let end = store.apply(end_by_id(&session_id), 2).await.unwrap();
    let since = store
        .apply(ended_since("2026-11-22T10:00:00.000Z", None, 100), 2)
        .await
        .unwrap();

    // Assert
    assert_eq!(
        end,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::NoSuchSession {}
        ))
    );
    let Receipt::EndedSince(SessionCallOutcome::Answered(page)) = since else {
        panic!("expected a page");
    };
    assert!(page.sessions.is_empty());
    store.caller.machine_id = mine;
}

#[tokio::test]
async fn crash_recovery_rotates_an_unused_secret_of_the_same_launch_once() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (session_id, first_secret) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let link = store.capture_connection(1).await;

    // Act
    let (rotated_id, rotated_secret) =
        registered(store.apply(crash_recovery("agent-a"), 1).await.unwrap());
    let mut other_workspace = register("agent-a");
    other_workspace.mode = RegisterMode::CrashRecovery {};
    store.add_workspace(801, "active").await;
    let machine = store.caller.machine_id.clone();
    store.allow(&machine, 801).await;
    other_workspace.workspace_id = Some(workspace(801));
    let mismatched = store
        .apply(Operation::Register(other_workspace), 2)
        .await
        .unwrap();
    let old_refused = store
        .authenticate(&link, &session_id, &presented(&first_secret), 3)
        .await;
    let new_admitted = store
        .authenticate(&link, &session_id, &presented(&rotated_secret), 4)
        .await;
    let after_use = store.apply(crash_recovery("agent-a"), 5).await.unwrap();

    // Assert
    assert_eq!(rotated_id, session_id);
    assert_ne!(rotated_secret, first_secret);
    assert_eq!(
        mismatched,
        answered_register(RegisterFleetSessionReply::AlreadyRegistered {})
    );
    assert!(old_refused.is_none());
    assert!(new_admitted.is_some());
    assert_eq!(
        after_use,
        answered_register(RegisterFleetSessionReply::AlreadyRegistered {})
    );
    assert_eq!(
        store
            .text("SELECT secret_binding_state FROM actor_machine_sessions")
            .await,
        "confirmed"
    );
    assert!(
        store
            .authenticate(&link, &session_id, &presented(&rotated_secret), 6)
            .await
            .is_some()
    );
}

/// F9: whichever of a first authenticated call and a crash-recovery register
/// commits first, the two never both succeed with different secrets.
#[tokio::test]
async fn a_first_authentication_and_a_crash_recovery_never_both_win() {
    for authentication_first in [true, false] {
        // Arrange
        let mut store = SessionStoreFixture::new().await;
        let (session_id, issued) = registered(
            store
                .apply(Operation::Register(register("agent-a")), 0)
                .await
                .unwrap(),
        );
        let link = store.capture_connection(1).await;

        // Act
        let (admitted, recovered) = if authentication_first {
            let admitted = store
                .authenticate(&link, &session_id, &presented(&issued), 1)
                .await;
            (
                admitted,
                store.apply(crash_recovery("agent-a"), 2).await.unwrap(),
            )
        } else {
            let recovered = store.apply(crash_recovery("agent-a"), 1).await.unwrap();
            let admitted = store
                .authenticate(&link, &session_id, &presented(&issued), 2)
                .await;
            (admitted, recovered)
        };

        // Assert
        let rotated = matches!(
            recovered,
            Receipt::Register(SessionCallOutcome::Answered(
                RegisterFleetSessionReply::Registered { .. }
            ))
        );
        assert!(
            admitted.is_some() != rotated,
            "authentication first: {authentication_first}; admitted {}, rotated {rotated}",
            admitted.is_some()
        );
        assert_eq!(admitted.is_some(), authentication_first);
    }
}

#[tokio::test]
async fn a_call_presenting_nothing_or_a_wrong_secret_confirms_nothing() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (session_id, _) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let link = store.capture_connection(1).await;

    // Act
    let nothing = store
        .authenticate(&link, &session_id, &PresentedSessionSecret::Nothing {}, 1)
        .await;
    let wrong = store
        .authenticate(&link, &session_id, &presented(&secret(99)), 2)
        .await;

    // Assert
    assert!(nothing.is_none() && wrong.is_none());
    assert_eq!(
        store
            .text("SELECT secret_binding_state FROM actor_machine_sessions")
            .await,
        "unconfirmed"
    );
    registered(store.apply(crash_recovery("agent-a"), 3).await.unwrap());
}

#[tokio::test]
async fn an_admitted_session_carries_the_address_its_own_row_was_registered_under() {
    // Arrange: two live sessions of one machine.
    let mut store = SessionStoreFixture::new().await;
    let (first_id, first_secret) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let (second_id, second_secret) = registered(
        store
            .apply(Operation::Register(register("agent-b")), 0)
            .await
            .unwrap(),
    );
    let link = store.capture_connection(1).await;

    // Act
    let first = store
        .authenticate(&link, &first_id, &presented(&first_secret), 1)
        .await
        .unwrap();
    let second = store
        .authenticate(&link, &second_id, &presented(&second_secret), 2)
        .await
        .unwrap();

    // Assert: each admission names its own row's machine and agent session.
    let address = |agent: &str| SessionRef {
        machine_id: store.caller.machine_id.clone(),
        session_id: agent.parse().unwrap(),
    };
    assert_eq!(first.address(), &address("agent-a"));
    assert_eq!(second.address(), &address("agent-b"));
    assert_eq!(first.scoped_session().session_id, first_id);
    assert_eq!(second.scoped_session().session_id, second_id);
}

#[tokio::test]
async fn noncurrent_enrollment_and_corrupt_rows_fail_closed() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    let current = store.caller.enrollment_id.clone();
    store.caller.enrollment_id = EnrollmentId::try_from(id(97)).unwrap();

    // Act
    let revoked = store
        .apply(Operation::Register(register("agent-b")), 1)
        .await
        .unwrap();
    store.caller.enrollment_id = current;
    store
        .execute(
            "UPDATE actor_machine_sessions SET session_state='future_state'",
            &[],
        )
        .await;
    let corrupt = store.apply(end_by_address("agent-a"), 2).await;

    // Assert
    assert_eq!(revoked, Receipt::Register(SessionCallOutcome::Revoked));
    assert!(
        matches!(corrupt, Err(SessionServiceError::Store(StoreFailure::Corrupt {
        reason: CorruptReason::UnknownKind { column },
    })) if column == "session_state")
    );
}

#[tokio::test]
async fn failure_after_the_actor_insert_rolls_the_whole_register_back() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let actors_before = store.count("SELECT COUNT(*) FROM actor_identities").await;
    store
        .execute(
            "CREATE TRIGGER fail_register BEFORE INSERT ON actor_machine_sessions BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            &[],
        )
        .await;

    // Act
    let failed = store
        .apply(Operation::Register(register("agent-a")), 0)
        .await;
    let actors_after_failure = store.count("SELECT COUNT(*) FROM actor_identities").await;
    store.execute("DROP TRIGGER fail_register", &[]).await;
    let retried = store
        .apply(Operation::Register(register("agent-a")), 1)
        .await
        .unwrap();

    // Assert
    assert!(matches!(
        failed,
        Err(SessionServiceError::Store(StoreFailure::Unavailable))
    ));
    assert_eq!(actors_after_failure, actors_before);
    registered(retried);
    assert_eq!(sessions_stored(&store).await, 1);
}
