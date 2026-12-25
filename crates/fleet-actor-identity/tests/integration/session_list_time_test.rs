//! Both SQLx walks must keep the raw time of an unreadable last row.
use super::super::{
    fixtures::{FIXED_TIME, Receipt},
    lifecycle::{end_by_address, ended_since},
};
use super::{
    Operation, SessionListMode, SessionListScope, SessionStoreFixture, organization_page, register,
    registered,
};
use fleet_actor_identity::SessionCallOutcome;

#[tokio::test]
async fn malformed_batch_boundary_does_not_hide_the_next_registered_or_ended_session() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let mut ids = Vec::new();
    for name in ["early", "damaged", "late"] {
        let (id, _) = registered(
            store
                .apply(Operation::Register(register(name)), 0)
                .await
                .unwrap(),
        );
        store.apply(end_by_address(name), 1).await.unwrap();
        ids.push(id);
    }
    for (id, time) in ids.iter().zip([
        "2026-12-01T00:00:00.000Z",
        "2026-13-45",
        "2027-01-01T00:00:00.000Z",
    ]) {
        store.execute(
            "UPDATE actor_machine_sessions SET registered_at=?,settled_at='2027-01-02T00:00:00.000Z' WHERE central_session_id=?",
            &[time, id.as_str()],
        ).await;
    }

    // Newest first, with the malformed time exactly at the lookahead.
    for scope in [
        SessionListScope::Organization {},
        SessionListScope::Machine {
            machine_id: store.caller.machine_id.clone(),
        },
    ] {
        let mut request = organization_page(SessionListMode::All, 1);
        request.scope = scope;
        let first = store.list_sessions(&org, request.clone(), 2).await.unwrap();
        assert_eq!(first.sessions.len(), 1);
        assert_eq!(first.sessions[0].session_id, ids[2]);
        assert_eq!(first.skipped.ids(), [ids[1].as_str()]);
        let cursor = first.next_cursor.unwrap();
        assert_eq!(cursor.last_session_id, ids[2]);
        request.cursor = Some(cursor);
        let last = store.list_sessions(&org, request, 2).await.unwrap();
        assert_eq!(last.sessions.len(), 1);
        assert_eq!(last.sessions[0].session_id, ids[0]);
        assert_eq!(last.skipped.ids(), [ids[1].as_str()]);
        assert!(last.next_cursor.is_none());
    }

    // Move the same three values to the other sort key so only the time
    // exercised by each reader is damaged. Endings are oldest first.
    store
        .execute(
            "UPDATE actor_machine_sessions SET settled_at=registered_at,registered_at=?",
            &[FIXED_TIME],
        )
        .await;
    let Receipt::EndedSince(SessionCallOutcome::Answered(first)) = store
        .apply(ended_since(FIXED_TIME, None, 1), 2)
        .await
        .unwrap()
    else {
        panic!("expected a page of endings")
    };
    assert_eq!(first.sessions.len(), 1);
    assert_eq!(first.sessions[0].central_session_id, ids[0]);
    let cursor = first.next.unwrap();
    assert_eq!(cursor.after, ids[0]);
    let request = ended_since(cursor.since.as_str(), Some(&cursor.after), 1);
    let Receipt::EndedSince(SessionCallOutcome::Answered(last)) =
        store.apply(request, 2).await.unwrap()
    else {
        panic!("expected the final ending")
    };
    assert_eq!(last.sessions.len(), 1);
    assert_eq!(last.sessions[0].central_session_id, ids[2]);
    assert!(last.next.is_none());
}
