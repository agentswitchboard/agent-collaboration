use fleet_actor_identity::{
    BoundSessionState, RecordedSessionCreator, RevokeSessionReply, RevokeSessionTarget,
    SessionCallOutcome,
};
use fleet_identity_protocol::{
    AbandonedSessionCause, BindFleetSession, BindFleetSessionReply, EndedSessionCause,
    OrganizationId, PresentedSessionSecret, SessionSettlement,
};
use workspace_ids::SessionRef;

use super::fixtures::{Operation, Receipt, SessionStoreFixture, create, id, reservation, time};

#[tokio::test]
async fn owner_revoke_settles_reserved_and_active_sessions_and_persists_before_replying() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let other_org: OrganizationId = id(701).try_into().unwrap();

    // Missing session -> NoSuchSession, no writes.
    assert_eq!(
        store
            .revoke(
                &org,
                RevokeSessionTarget::CentralId {
                    session_id: id(999).parse().unwrap()
                },
                0
            )
            .await
            .unwrap(),
        SessionCallOutcome::Answered(RevokeSessionReply::NoSuchSession {})
    );

    // Wrong organization -> Revoked, zero reads.
    store.dispatched_reads();
    assert_eq!(
        store
            .revoke(
                &other_org,
                RevokeSessionTarget::CentralId {
                    session_id: id(999).parse().unwrap()
                },
                0
            )
            .await
            .unwrap(),
        SessionCallOutcome::Revoked
    );
    assert!(store.dispatched_reads().is_empty());

    // Revoking a Reserved session by CentralId -> Abandoned(Revoked) (R7, D16).
    let (reserved_id, reserved_secret) = reservation(
        store
            .apply(Operation::Create(create(10, 1)), 0)
            .await
            .unwrap(),
    );
    assert_eq!(
        store.lookup_by_id(&org, &reserved_id, 1).await.unwrap(),
        None,
        "Reserved session must not appear as a public actor (R16)"
    );
    let revoked_reserved = store
        .revoke(
            &org,
            RevokeSessionTarget::CentralId {
                session_id: reserved_id.clone(),
            },
            5,
        )
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RevokeSessionReply::Settled {
        session_id,
        machine_id,
        settlement:
            SessionSettlement::Abandoned {
                cause: AbandonedSessionCause::Revoked {},
                time: settled_time,
            },
    }) = revoked_reserved
    else {
        panic!("expected Abandoned(Revoked), got {revoked_reserved:?}");
    };
    assert_eq!(session_id, reserved_id);
    assert_eq!(machine_id, store.caller.machine_id);
    assert_eq!(settled_time.as_str(), "2026-11-22T10:00:00.005Z");

    // Repeating revoke returns AlreadySettled with identical settlement; Bind sees settlement;
    // lookup still returns None (R16).
    assert_eq!(
        store
            .revoke(
                &org,
                RevokeSessionTarget::CentralId {
                    session_id: reserved_id.clone(),
                },
                10,
            )
            .await
            .unwrap(),
        SessionCallOutcome::Answered(RevokeSessionReply::AlreadySettled {
            settlement: SessionSettlement::Abandoned {
                cause: AbandonedSessionCause::Revoked {},
                time: settled_time.clone(),
            },
        })
    );
    assert_eq!(
        store
            .apply(
                Operation::Bind(BindFleetSession {
                    session_id: reserved_id.clone(),
                    harness_session_id: "never-bound".parse().unwrap(),
                    secret: reserved_secret,
                }),
                6,
            )
            .await
            .unwrap(),
        Receipt::Bind(SessionCallOutcome::Answered(
            BindFleetSessionReply::Settled {
                settlement: SessionSettlement::Abandoned {
                    cause: AbandonedSessionCause::Revoked {},
                    time: settled_time,
                },
            }
        ))
    );
    assert_eq!(
        store.lookup_by_id(&org, &reserved_id, 10).await.unwrap(),
        None
    );

    // Revoking an Active session by its bound address -> Ended(Revoked), secret immediately dead,
    // and bound record remains readable by both ID and address (R4, R7).
    let (active_id, active_secret) = reservation(
        store
            .apply(Operation::Create(create(11, 1)), 20)
            .await
            .unwrap(),
    );
    let address = SessionRef {
        machine_id: store.caller.machine_id.clone(),
        session_id: "revoke-by-address".parse().unwrap(),
    };
    store
        .apply(
            Operation::Bind(BindFleetSession {
                session_id: active_id.clone(),
                harness_session_id: address.session_id.clone(),
                secret: active_secret.clone(),
            }),
            25,
        )
        .await
        .unwrap();
    let revoked_active = store
        .revoke(
            &org,
            RevokeSessionTarget::Address {
                address: address.clone(),
            },
            30,
        )
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RevokeSessionReply::Settled {
        session_id: revoked_id,
        settlement:
            SessionSettlement::Ended {
                cause: EndedSessionCause::Revoked {},
                time: ended_time,
            },
        ..
    }) = revoked_active
    else {
        panic!("expected Ended(Revoked), got {revoked_active:?}");
    };
    assert_eq!(revoked_id, active_id);
    assert_eq!(ended_time.as_str(), "2026-11-22T10:00:00.030Z");

    // Secret authentication is immediately refused after revoke.
    let conn = store.capture_connection(31).await;
    assert!(
        store
            .authenticate(
                &conn,
                &active_id,
                &PresentedSessionSecret::Secret {
                    secret: active_secret,
                },
            )
            .await
            .is_none()
    );

    // R4: Ended session remains readable by both CentralId and SessionRef address.
    let by_id = store
        .lookup_by_id(&org, &active_id, 35)
        .await
        .unwrap()
        .expect("ended session must stay readable by id");
    let by_addr = store
        .lookup_by_address(&org, &address, 35)
        .await
        .unwrap()
        .expect("ended session must stay readable by address");
    assert_eq!(by_id, by_addr);
    assert_eq!(
        by_id.state,
        BoundSessionState::Ended {
            cause: EndedSessionCause::Revoked {},
            at: time(30),
        }
    );
    assert_eq!(by_id.bound_at, time(25));
    assert_eq!(by_id.creator, RecordedSessionCreator::Operator);

    // Cross-organization lookup returns None with zero reads (R14).
    store.dispatched_reads();
    assert_eq!(
        store
            .lookup_by_id(&other_org, &active_id, 35)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .lookup_by_address(&other_org, &address, 35)
            .await
            .unwrap(),
        None
    );
    assert!(store.dispatched_reads().is_empty());

    // Revoking an already-expired reservation persists Abandoned(TimeRanOut) before replying,
    // so a subsequent clock rollback still observes TimeRanOut (D15, R13).
    let (expired_id, _) = reservation(
        store
            .apply(Operation::Create(create(12, 1)), 100)
            .await
            .unwrap(),
    );
    let expired_reply = store
        .revoke(
            &org,
            RevokeSessionTarget::CentralId {
                session_id: expired_id.clone(),
            },
            600_100,
        )
        .await
        .unwrap();
    assert_eq!(
        expired_reply,
        SessionCallOutcome::Answered(RevokeSessionReply::AlreadySettled {
            settlement: SessionSettlement::Abandoned {
                cause: AbandonedSessionCause::TimeRanOut {},
                time: "2026-11-22T10:10:00.100Z".to_owned().try_into().unwrap(),
            },
        })
    );
    assert_eq!(
        store
            .revoke(
                &org,
                RevokeSessionTarget::CentralId {
                    session_id: expired_id,
                },
                500_000,
            )
            .await
            .unwrap(),
        expired_reply
    );
}
