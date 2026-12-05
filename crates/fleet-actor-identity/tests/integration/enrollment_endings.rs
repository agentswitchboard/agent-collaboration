use central_storage::StoreFailure;
use fleet_actor_identity::{SessionAvailability, SessionCallOutcome, SessionServiceError};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, EndedSessionsPage, EndedSessionsSince,
    EnrollmentId, RouterEndCause,
};
use sqlx::Connection;

use super::fixtures::{
    FIXED_TIME, Operation, Receipt, SessionStoreFixture, id, register, registered,
};

pub(super) async fn replace_enrollment(
    store: &mut SessionStoreFixture,
    cause: &str,
    ended_at: &str,
) {
    let mut connection = store.open().await;
    let mut transaction = connection.begin().await.unwrap();
    let new_enrollment: EnrollmentId = id(95).try_into().unwrap();
    sqlx::query("UPDATE login_machine_approvals SET state='ended',end_reason=?,last_grant_at=NULL,ended_at=?,updated_at=? WHERE approval_id=?")
        .bind(cause).bind(ended_at).bind(ended_at).bind(store.caller.enrollment_id.as_str())
        .execute(&mut *transaction).await.unwrap();
    sqlx::query(
        "UPDATE login_machines SET enrollment_generation=3,updated_at=? WHERE machine_id=?",
    )
    .bind(ended_at)
    .bind(store.caller.machine_id.as_str())
    .execute(&mut *transaction)
    .await
    .unwrap();
    sqlx::query("INSERT INTO login_machine_approvals (approval_id,request_id,machine_id,label,allowed_workspaces,state,approved_by_person_id,permission_checked,base_generation,code_expires_at,machine_client_id,last_grant_at,created_at,updated_at) VALUES (?,?,?,'Test machine','[]','enrolled',?,'machine:enroll',2,?,?,?,?,?)")
        .bind(new_enrollment.as_str()).bind(id(96)).bind(store.caller.machine_id.as_str())
        .bind(id(4)).bind(FIXED_TIME).bind(new_enrollment.as_str()).bind(FIXED_TIME)
        .bind(ended_at).bind(ended_at).execute(&mut *transaction).await.unwrap();
    transaction.commit().await.unwrap();
    connection.close().await.unwrap();
    store.caller.enrollment_id = new_enrollment;
}

fn end_by_address(agent: &str) -> Operation {
    Operation::End(EndFleetSession {
        target: EndSessionTarget::Address {
            agent_session_id: agent.parse().unwrap(),
        },
        cause: RouterEndCause::GivenUp {},
    })
}

#[tokio::test]
async fn every_terminal_enrollment_ending_detaches_its_sessions_without_ending_them() {
    let ended_at = "2026-11-22T10:00:02.000Z";
    for cause in ["superseded", "owner", "idle"] {
        // Arrange
        let mut store = SessionStoreFixture::new().await;
        let (session_id, _) = registered(
            store
                .apply(Operation::Register(register("session-address")), 0)
                .await
                .unwrap(),
        );
        let old_enrollment = store.caller.enrollment_id.clone();
        let old_connection = store.capture_connection(1).await;
        replace_enrollment(&mut store, cause, ended_at).await;

        // Act
        let current = store.caller.enrollment_id.clone();
        store.caller.enrollment_id = old_enrollment;
        let old_facts = store.facts(&session_id).await;
        let old_register = store
            .apply_with_connection(
                Operation::Register(register("another")),
                2_001,
                Some(&old_connection),
            )
            .await
            .unwrap();
        store.caller.enrollment_id = current;
        let ended = store
            .apply(end_by_address("session-address"), 2_001)
            .await
            .unwrap();

        // Assert: old enrollment authority is disabled, and the session stays recoverable (not ended).
        assert_eq!(old_facts, SessionAvailability::Unavailable);
        assert_eq!(old_register, Receipt::Register(SessionCallOutcome::Revoked));
        assert_eq!(
            ended,
            Receipt::End(SessionCallOutcome::Answered(
                EndFleetSessionReply::NoSuchSession {}
            )),
            "{cause}"
        );
        assert_eq!(
            store
                .count("SELECT COUNT(*) FROM actor_machine_sessions WHERE session_state='ended'")
                .await,
            0
        );
    }
}

/// D111 Option A: the transaction that ends an enrollment detaches its active
/// sessions as recoverable rather than terminally ending them, so ended-since
/// omits them and lookup reads them detached at max(ended_at, registered_at).
#[tokio::test]
async fn an_ended_enrollment_detaches_its_sessions_without_listing_them_ended() {
    // Arrange: the enrollment ends at +2 s, by a clock that has moved back
    // behind the second session's registration at +5 s.
    let mut store = SessionStoreFixture::new().await;
    let (early, _) = registered(
        store
            .apply(Operation::Register(register("early")), 0)
            .await
            .unwrap(),
    );
    let (late, _) = registered(
        store
            .apply(Operation::Register(register("late")), 5_000)
            .await
            .unwrap(),
    );
    let ended_enrollment = store.caller.enrollment_id.clone();
    replace_enrollment(&mut store, "owner", "2026-11-22T10:00:02.000Z").await;

    // Act
    store
        .settle_ended_enrollment(&ended_enrollment)
        .await
        .unwrap();
    let page = store
        .apply(
            Operation::EndedSince(EndedSessionsSince {
                since: FIXED_TIME.to_owned().try_into().unwrap(),
                after: None,
                limit: 100.try_into().unwrap(),
            }),
            6_000,
        )
        .await
        .unwrap();
    let point_read = store.apply(end_by_address("late"), 7_000).await.unwrap();
    store
        .settle_ended_enrollment(&ended_enrollment)
        .await
        .unwrap();
    let early_record = store
        .lookup_by_id(store.organization_id(), &early)
        .await
        .unwrap()
        .unwrap();
    let late_record = store
        .lookup_by_id(store.organization_id(), &late)
        .await
        .unwrap()
        .unwrap();

    // Assert
    assert_eq!(
        page,
        Receipt::EndedSince(SessionCallOutcome::Answered(EndedSessionsPage {
            sessions: Vec::new(),
            next: None,
        }))
    );
    assert_eq!(
        point_read,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::NoSuchSession {}
        ))
    );
    assert_eq!(
        early_record.state,
        fleet_actor_identity::RegisteredSessionState::Detached {
            at: "2026-11-22T10:00:02.000Z".parse().unwrap(),
        }
    );
    assert_eq!(
        late_record.state,
        fleet_actor_identity::RegisteredSessionState::Detached {
            at: "2026-11-22T10:00:05.000Z".parse().unwrap(),
        }
    );
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions WHERE session_state='detached'")
            .await,
        2
    );
}

#[tokio::test]
async fn settling_an_enrollment_that_has_not_ended_is_corrupt() {
    // Arrange
    let store = SessionStoreFixture::new().await;

    // Act
    let refused = store
        .settle_ended_enrollment(&store.caller.enrollment_id)
        .await;

    // Assert
    assert!(matches!(refused, Err(StoreFailure::Corrupt { .. })));
}

#[tokio::test]
async fn a_failed_settlement_write_does_not_escape_its_transaction() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    registered(
        store
            .apply(Operation::Register(register("agent-a")), 0)
            .await
            .unwrap(),
    );
    store
        .execute(
            "CREATE TRIGGER refuse_settlement BEFORE UPDATE ON actor_machine_sessions BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            &[],
        )
        .await;

    // Act
    let failed = store.apply(end_by_address("agent-a"), 1).await;
    let still_active = store
        .count("SELECT COUNT(*) FROM actor_machine_sessions WHERE session_state='active'")
        .await;
    store.execute("DROP TRIGGER refuse_settlement", &[]).await;
    let settled = store.apply(end_by_address("agent-a"), 2).await.unwrap();

    // Assert
    assert!(matches!(
        failed,
        Err(SessionServiceError::Store(StoreFailure::Unavailable))
    ));
    assert_eq!(still_active, 1);
    assert!(matches!(
        settled,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::Settled { .. }
        ))
    ));
}
