use fleet_actor_identity::{
    RecordedSessionCreator, RegisteredSessionState, RevokeSessionReply, RevokeSessionTarget,
    SessionCallOutcome,
};
use fleet_identity_protocol::{EndedSessionCause, OrganizationId, SessionSettlement};
use workspace_ids::SessionRef;

use super::fixtures::{Operation, SessionStoreFixture, id, presented, register, registered, time};

#[tokio::test]
async fn owner_revoke_ends_an_active_session_at_once_and_keeps_it_readable() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let other_org: OrganizationId = id(701).try_into().unwrap();
    let (active_id, active_secret) = registered(
        store
            .apply(Operation::Register(register("revoke-by-address")), 25)
            .await
            .unwrap(),
    );
    let address = SessionRef {
        machine_id: store.caller.machine_id.clone(),
        session_id: "revoke-by-address".parse().unwrap(),
    };

    // Act
    let missing = store
        .revoke(
            &org,
            RevokeSessionTarget::CentralId {
                session_id: id(999).parse().unwrap(),
            },
            0,
        )
        .await
        .unwrap();
    store.dispatched_reads();
    let foreign = store
        .revoke(
            &other_org,
            RevokeSessionTarget::CentralId {
                session_id: active_id.clone(),
            },
            0,
        )
        .await
        .unwrap();
    let foreign_reads = store.dispatched_reads();
    let revoked = store
        .revoke(
            &org,
            RevokeSessionTarget::Address {
                address: address.clone(),
            },
            30,
        )
        .await
        .unwrap();
    let repeat = store
        .revoke(
            &org,
            RevokeSessionTarget::CentralId {
                session_id: active_id.clone(),
            },
            20,
        )
        .await
        .unwrap();
    let conn = store.capture_connection(31).await;
    let refused = store
        .authenticate(&conn, &active_id, &presented(&active_secret), 31)
        .await;

    // Assert
    assert_eq!(
        missing,
        SessionCallOutcome::Answered(RevokeSessionReply::NoSuchSession {})
    );
    assert_eq!(foreign, SessionCallOutcome::Revoked);
    assert!(foreign_reads.is_empty());
    let settlement = SessionSettlement::Ended {
        cause: EndedSessionCause::Revoked {},
        time: "2026-11-22T10:00:00.030Z".to_owned().try_into().unwrap(),
    };
    assert_eq!(
        revoked,
        SessionCallOutcome::Answered(RevokeSessionReply::Settled {
            session_id: active_id.clone(),
            machine_id: store.caller.machine_id.clone(),
            settlement: settlement.clone(),
        })
    );
    assert_eq!(
        repeat,
        SessionCallOutcome::Answered(RevokeSessionReply::AlreadySettled { settlement })
    );
    assert!(refused.is_none());

    // R4: an ended session stays readable by its central id and address.
    let by_id = store
        .lookup_by_id(&org, &active_id)
        .await
        .unwrap()
        .expect("ended session must stay readable by id");
    let by_address = store
        .lookup_by_address(&org, &address)
        .await
        .unwrap()
        .expect("ended session must stay readable by address");
    assert_eq!(by_id, by_address);
    assert_eq!(
        by_id.state,
        RegisteredSessionState::Ended {
            cause: EndedSessionCause::Revoked {},
            at: time(30),
        }
    );
    assert_eq!(by_id.registered_at, time(25));
    assert_eq!(by_id.creator, RecordedSessionCreator::Operator);

    // R14: another organization reads nothing.
    store.dispatched_reads();
    assert_eq!(
        store.lookup_by_id(&other_org, &active_id).await.unwrap(),
        None
    );
    assert_eq!(
        store.lookup_by_address(&other_org, &address).await.unwrap(),
        None
    );
    assert!(store.dispatched_reads().is_empty());
}
