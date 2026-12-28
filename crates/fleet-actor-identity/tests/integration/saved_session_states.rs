//! Durable session authority, replay and paging on the production schema.
use super::fixtures::{
    FIXED_TIME, Operation, Receipt, SessionStoreFixture, WORKSPACE, delegate, id, presented,
    register, registered, time,
};
use super::session_requests::fixture_address;
use fleet_actor_identity::{RegisteredSessionState, SessionCallOutcome::Answered};
use fleet_identity_protocol::{
    AttachmentGeneration, CloseFleetSession, CloseFleetSessionReply as Close, CloseSessionTarget,
    ClosedMachineSessions, EndFleetSession, EndFleetSessionReply, EndSessionTarget,
    EndedSessionCause, ReopenFleetSession, ReopenFleetSessionReply as Reopen, ReopenSessionTarget,
    RouterEndCause, SessionCloseCaller as Caller, SessionProofRefusal,
    SessionRecipientStanding as Standing, SessionSecret,
};
use workspace_ids::CentralSessionId;

fn close(target: &CentralSessionId, caller: Caller) -> Operation {
    Operation::Close(CloseFleetSession {
        target: CloseSessionTarget::CentralId {
            session_id: target.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        caller,
    })
}
fn reopen(target: &CentralSessionId, caller: Caller) -> Operation {
    Operation::Reopen(ReopenFleetSession {
        target: ReopenSessionTarget::CentralId {
            session_id: target.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        caller,
    })
}
fn operator() -> Caller {
    Caller::RouterOperator {}
}
fn caller(actor: &CentralSessionId, secret: &SessionSecret) -> Caller {
    Caller::Session {
        session_id: actor.clone(),
        presented: presented(secret),
    }
}
async fn launch(store: &mut SessionStoreFixture, name: &str) -> (CentralSessionId, SessionSecret) {
    registered(
        store
            .apply(Operation::Register(register(name)), 0)
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn parent_controls_its_worker_while_peers_cannot_change_either_state() {
    let mut store = SessionStoreFixture::new().await;
    let (parent, key) = launch(&mut store, "parent").await;
    let (peer, other) = launch(&mut store, "peer").await;
    let (child, secret) = registered(
        store
            .apply(
                Operation::Register(delegate("child", &parent, &key, None)),
                1,
            )
            .await
            .unwrap(),
    );
    let address = fixture_address(&store.caller.machine_id, "child");
    let link = store.capture_connection(2).await;
    for denied in [
        caller(&peer, &other),
        caller(&parent, &other),
        caller(&child, &secret),
    ] {
        assert_eq!(
            store.apply(close(&child, denied), 2).await.unwrap(),
            Receipt::Close(Answered(Close::NotAuthorized {}))
        );
    }
    assert!(matches!(
        store.recipient_standing(&address).await.unwrap(),
        Standing::Live { .. }
    ));
    let receipt = store
        .apply(close(&child, caller(&parent, &key)), 3)
        .await
        .unwrap();
    let Receipt::Close(Answered(Close::Closed { closed_at, .. })) = receipt else {
        panic!("{receipt:?}")
    };
    assert_eq!(closed_at.as_str(), "2026-11-22T10:00:00.003Z");
    assert_eq!(
        store.apply(close(&child, operator()), 4).await.unwrap(),
        Receipt::Close(Answered(Close::AlreadyClosed {
            central_session_id: child.clone(),
            address: address.clone(),
            closed_at
        }))
    );
    assert_eq!(
        store
            .apply(reopen(&child, caller(&peer, &other)), 5)
            .await
            .unwrap(),
        Receipt::Reopen(Answered(Reopen::NotAuthorized {}))
    );
    assert_eq!(
        store.recipient_standing(&address).await.unwrap(),
        Standing::Closed {
            session_id: child.clone()
        }
    );
    assert!(matches!(
        store
            .authenticate_link_session(&link, &child, &presented(&secret), &address, 6)
            .await
            .unwrap(),
        Err(SessionProofRefusal::SessionClosed)
    ));
    assert!(matches!(
        store
            .apply(reopen(&child, caller(&parent, &key)), 7)
            .await
            .unwrap(),
        Receipt::Reopen(Answered(Reopen::Reopened { .. }))
    ));
    assert!(
        store
            .authenticate(&link, &child, &presented(&secret), 8)
            .await
            .is_some()
    );
    assert!(matches!(
        store.apply(reopen(&child, operator()), 9).await.unwrap(),
        Receipt::Reopen(Answered(Reopen::AlreadyOpen { .. }))
    ));
}

#[tokio::test]
async fn equal_close_times_page_without_duplicates_and_archive_remains_sealed() {
    let mut store = SessionStoreFixture::new().await;
    let (first, _) = launch(&mut store, "one").await;
    let (second, _) = launch(&mut store, "two").await;
    for target in [&second, &first] {
        assert!(matches!(
            store.apply(close(target, operator()), 4).await.unwrap(),
            Receipt::Close(Answered(Close::Closed { .. }))
        ));
    }
    let request = ClosedMachineSessions {
        after_closed_at: None,
        after_session_id: None,
        limit: 1u8.try_into().unwrap(),
    };
    let Receipt::Closed(Answered(page)) = store
        .apply(Operation::Closed(request.clone()), 5)
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(page.sessions.len(), 1);
    assert_eq!(page.sessions[0].central_session_id, first);
    let cursor = page.next.unwrap();
    let next = ClosedMachineSessions {
        after_closed_at: Some(cursor.closed_at),
        after_session_id: Some(cursor.central_session_id),
        ..request
    };
    let Receipt::Closed(Answered(last)) = store.apply(Operation::Closed(next), 6).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(last.sessions.len(), 1);
    assert_eq!(last.sessions[0].central_session_id, second);
    assert!(last.next.is_none());
    let archive = Operation::End(EndFleetSession {
        target: EndSessionTarget::CentralId {
            session_id: first.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
        cause: RouterEndCause::EndedForGood {},
    });
    assert!(matches!(
        store.apply(archive, 7).await.unwrap(),
        Receipt::End(Answered(EndFleetSessionReply::Settled { .. }))
    ));
    assert!(matches!(
        store.apply(reopen(&first, operator()), 8).await.unwrap(),
        Receipt::Reopen(Answered(Reopen::SessionEnded { .. }))
    ));
    assert!(matches!(
        store.apply(close(&first, operator()), 9).await.unwrap(),
        Receipt::Close(Answered(Close::AlreadyEnded { .. }))
    ));
    assert_eq!(store.count("SELECT count(*) FROM actor_machine_sessions WHERE session_state='ended' AND closed_at IS NULL").await,1);
}

#[tokio::test]
async fn upgrade_preserves_all_legacy_session_shapes_and_rejects_corrupt_close_times() {
    let history = fleet_storage_schema::workspace_migrations::central_migrator();
    let original = sqlx::migrate::Migrator::with_migrations(
        history
            .iter()
            .filter(|m| m.version <= 40)
            .cloned()
            .collect(),
    );
    let mut store = SessionStoreFixture::with_schema(id(700).try_into().unwrap(), original).await;
    let machine = store.caller.machine_id.as_str();
    let enrollment = store.caller.enrollment_id.as_str();
    let hash = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    for (index, state) in [(100, "active"), (101, "detached"), (102, "ended")] {
        let identifier = id(index);
        store.execute("INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)", &[&identifier,FIXED_TIME]).await;
        store.execute("INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at,settled_cause,settled_at)
        VALUES (?1,?2,?3,?4,?2,?3,?4,1,?5,'codex','ordinary','operator',?6,'confirmed',?4,?7,?7,?7,CASE WHEN ?4='ended' THEN 'ended_for_good' END,CASE WHEN ?4='ended' THEN ?7 END)",
        &[&identifier,machine,enrollment,state,&id(WORKSPACE),hash,FIXED_TIME]).await;
    }
    history.run(&mut store.open().await).await.unwrap();
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions WHERE closed_at IS NULL")
            .await,
        3
    );
    for (index, expected) in [
        (100, RegisteredSessionState::Active {}),
        (101, RegisteredSessionState::Detached { at: time(0) }),
        (
            102,
            RegisteredSessionState::Ended {
                cause: EndedSessionCause::EndedForGood {},
                at: time(0),
            },
        ),
    ] {
        let session_id = id(index).parse().unwrap();
        let record = store
            .lookup_by_id(store.organization_id(), &session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.session_id, session_id);
        assert_eq!(record.state, expected);
    }
    let active = id(100).parse().unwrap();
    assert!(matches!(
        store.apply(close(&active, operator()), 1).await.unwrap(),
        Receipt::Close(Answered(Close::Closed { .. }))
    ));
    assert!(matches!(
        store.apply(reopen(&active, operator()), 2).await.unwrap(),
        Receipt::Reopen(Answered(Reopen::Reopened { .. }))
    ));
    assert!(matches!(
        store
            .apply(super::lifecycle::end_by_id(&active), 3)
            .await
            .unwrap(),
        Receipt::End(Answered(EndFleetSessionReply::Settled { .. }))
    ));
    for (state, stamp) in [
        ("active", FIXED_TIME),
        ("closed", ""),
        ("closed", "2025-01-01T00:00:00.000Z"),
        ("detached", "garbage"),
        ("ended", FIXED_TIME),
    ] {
        store.execute("UPDATE actor_machine_sessions SET session_state=?1,closed_at=NULLIF(?2,''),settled_at=NULL,settled_cause=NULL WHERE central_session_id=?3",&[state,stamp,active.as_str()]).await;
        assert!(
            store
                .lookup_by_id(store.organization_id(), &active)
                .await
                .is_err(),
            "{state} {stamp}"
        );
    }
}
