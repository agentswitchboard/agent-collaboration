use super::{HISTORICAL_DATABASE, SERVICE_ID, expected_sessions, session_ref};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

use switchboard_session_store::{
    ProviderOperationStore,
    side_session_records::{
        KeepRejection, LeaseLifetime, SideOpening, SideReceipt, SideSessionState,
    },
};
use workspace_ids::{AttachmentGeneration, SessionReadAddress};

fn address(id: &str) -> super::TestResult<SessionReadAddress> {
    Ok(SessionReadAddress {
        machine_id: SERVICE_ID.parse()?,
        session_id: id.parse()?,
        attachment_generation: AttachmentGeneration::INITIAL,
    })
}

fn opening() -> super::TestResult<SideOpening> {
    Ok(SideOpening {
        id: "019abcde-f001-7a23-8b45-6789abcdef21".parse()?,
        request: "019abcde-f001-7a23-8b45-6789abcdef22".parse()?,
        lease: "019abcde-f001-7a23-8b45-6789abcdef23".parse()?,
        owner: "019abcde-f001-7a23-8b45-6789abcdef24".parse()?,
        workspace: Some("019abcde-f001-7a23-8b45-6789abcdef25".parse()?),
        parent: address("saved-with-setup")?,
        child: address("private-child")?,
        endpoint: session_ref("claude-local", "private-child")?.endpoint,
    })
}

#[tokio::test]
async fn filled_store_preserves_originals_and_hides_child_until_same_id_keep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    std::fs::write(&path, HISTORICAL_DATABASE).unwrap();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|m| m.version <= 20261230000001)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO ephemeral_side_forks VALUES ('019abcde-f001-7a23-8b45-6789abcdef26',?,'claude-local','inline',1,1)").bind(SERVICE_ID).execute(&mut db).await.unwrap();
    db.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let open = opening().unwrap();
    let [parent, other] = expected_sessions().unwrap();
    let originals = vec![other, parent.clone()];
    assert_eq!(
        store.list_sessions(&open.endpoint).await.unwrap(),
        originals
    );
    assert_eq!(
        store.pending_ephemeral_forks(&open.endpoint).await.unwrap(),
        ["inline"]
    );
    store.reserve_side_binding(&open, 100).await.unwrap();
    assert!(
        store
            .side_receipt(&open.owner, &open.request)
            .await
            .unwrap()
            .is_none()
    );
    let reply = store.confirm_side_binding(&open, 100).await.unwrap();
    let mut child = parent.clone();
    child.target = session_ref("claude-local", "private-child").unwrap();
    store.record_session(&child).await.unwrap();
    assert_eq!(
        store.list_sessions(&open.endpoint).await.unwrap(),
        originals
    );
    assert_eq!(
        store.active_side_children(&parent.target).await.unwrap(),
        std::slice::from_ref(&child.target)
    );
    let side = store.side_session(&child.target).await.unwrap().unwrap();
    let other_person = SERVICE_ID.parse().unwrap();
    assert!(!side.permits_access(&other_person, Some(&open.lease), 101));
    assert!(!side.permits_access(&open.owner, None, 101));
    assert!(
        store
            .side_receipt(&other_person, &open.request)
            .await
            .unwrap()
            .is_none()
    );
    assert!(side.permits_access(&open.owner, Some(&open.lease), 101));
    let kept = SideReceipt::Kept {
        session: open.child.clone(),
    };
    let request = "019abcde-f001-7a23-8b45-6789abcdef27".parse().unwrap();
    // A duplicate receipt rolls the state change back.
    assert!(
        store
            .begin_side_keep(&side, &open.child, &open.request, 102)
            .await
            .is_err()
    );
    assert_eq!(
        store.list_sessions(&open.endpoint).await.unwrap(),
        originals
    );
    store
        .begin_side_keep(&side, &open.child, &request, 103)
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    store.restart_side_follows(900000).await.unwrap();
    assert_eq!(
        store.pending_side_keeps().await.unwrap(),
        std::slice::from_ref(&child.target)
    );
    assert!(store.due_side_sessions(900000).await.unwrap().is_empty());
    assert!(
        store
            .active_side_children(&parent.target)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .finish_side_session(&side, None, 900000)
            .await
            .is_err()
    );
    let pending = store.side_session(&child.target).await.unwrap().unwrap();
    assert!(pending.permits_access(&open.owner, Some(&open.lease), 900000));
    let mut changes = store.subscribe_binding_writes();
    assert_eq!(
        store
            .settle_side_keep(&pending, true, false, 900001)
            .await
            .unwrap(),
        kept
    );
    assert_eq!(
        changes.try_recv().unwrap(),
        Some(open.child.session_id.clone())
    );
    assert!(store.finish_side_session(&side, None, 104).await.is_err());
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let sessions = store.list_sessions(&open.endpoint).await.unwrap();
    assert_eq!(sessions.len(), 3);
    assert!(sessions.contains(&child));
    assert_eq!(
        store
            .side_receipt(&open.owner, &open.request)
            .await
            .unwrap(),
        Some((reply, Some(SideSessionState::Kept)))
    );
    assert_eq!(
        store.side_receipt(&open.owner, &request).await.unwrap(),
        Some((kept, Some(SideSessionState::Kept)))
    );
    assert!(
        store
            .active_side_children(&parent.target)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn restart_reanchors_only_lost_follows_and_refuses_late_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let open = opening().unwrap();
    let child = session_ref("claude-local", "private-child").unwrap();
    store.reserve_side_binding(&open, 1).await.unwrap();
    store.confirm_side_binding(&open, 1).await.unwrap();
    let side = store.side_session(&child).await.unwrap().unwrap();
    assert!(
        store
            .set_side_followed(&side, &open.owner, &SERVICE_ID.parse().unwrap(), true, 2)
            .await
            .is_err()
    );
    store
        .set_side_followed(&side, &open.owner, &open.lease, true, 3)
        .await
        .unwrap();
    assert!(store.due_side_sessions(700_000).await.unwrap().is_empty());
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    store.restart_side_follows(800_000).await.unwrap();
    let side = store.side_session(&child).await.unwrap().unwrap();
    assert_eq!(
        side.lifetime,
        LeaseLifetime::Unfollowed {
            since_ms: 800_000,
            expires_ms: 1_400_000
        }
    );
    store
        .set_side_followed(&side, &open.owner, &open.lease, true, 1_399_999)
        .await
        .unwrap();
    store
        .set_side_followed(&side, &open.owner, &open.lease, false, 1_500_000)
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    store.restart_side_follows(2_099_000).await.unwrap();
    assert!(store.due_side_sessions(2_099_000).await.unwrap().is_empty());
    assert_eq!(
        store.due_side_sessions(2_100_000).await.unwrap(),
        std::slice::from_ref(&child)
    );
    assert!(
        store
            .set_side_followed(&side, &open.owner, &open.lease, true, 2_100_000)
            .await
            .is_err()
    );
    let disposed = SideReceipt::Disposed;
    let request = "019abcde-f001-7a23-8b45-6789abcdef28".parse().unwrap();
    store
        .finish_side_session(&side, Some((&request, &disposed)), 2_100_000)
        .await
        .unwrap();
    assert_eq!(
        store.side_receipt(&open.owner, &request).await.unwrap(),
        Some((disposed, Some(SideSessionState::Disposed)))
    );
    assert!(store.due_side_sessions(2_100_001).await.unwrap().is_empty());
}

#[tokio::test]
async fn rejection_replays_only_for_its_owner_and_cannot_be_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let open = opening().unwrap();
    let denied = SideReceipt::KeepRefused(KeepRejection::WrongLease);
    store
        .record_side_rejection(&open.owner, &open.request, &denied, 1)
        .await
        .unwrap();
    store.close().await.unwrap();
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    assert!(store.reserve_side_binding(&open, 2).await.is_err());
    assert_eq!(
        store
            .side_receipt(&open.owner, &open.request)
            .await
            .unwrap(),
        Some((denied, None))
    );
    assert_eq!(
        store
            .side_receipt(&SERVICE_ID.parse().unwrap(), &open.request)
            .await
            .unwrap(),
        None
    );
    assert!(
        store
            .active_side_children(&session_ref("claude-local", "saved-with-setup").unwrap())
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn receipts_require_an_existing_session_unless_the_request_was_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receipts.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    let open = opening().unwrap();
    let denied = SideReceipt::KeepRefused(KeepRejection::WrongLease);
    store
        .record_side_rejection(&open.owner, &open.request, &denied, 1)
        .await
        .unwrap();
    assert_eq!(
        store
            .side_receipt(&open.owner, &open.request)
            .await
            .unwrap(),
        Some((denied, None))
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .foreign_keys(true),
    )
    .await
    .unwrap();
    let error=sqlx::query("INSERT INTO ephemeral_side_requests VALUES (?, ?, ?, 'dispose', '{}','2026-12-30','2026-12-30')")
.bind("019abcde-f001-7a23-8b45-6789abcdef29").bind(open.owner.as_str()).bind(open.id.as_str()).execute(&mut db).await.unwrap_err();
    assert!(
        error
            .as_database_error()
            .unwrap()
            .is_foreign_key_violation()
    );
}
