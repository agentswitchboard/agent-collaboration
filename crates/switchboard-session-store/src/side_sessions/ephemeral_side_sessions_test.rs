//! Measure the exact statements used by the lease store with unrelated active sessions.
use super::*;
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn measure(size: i64) -> Vec<usize> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&dir.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let service = "019f0000-0000-7000-8000-000000000001";
    let endpoint = "claude-local";
    let db = store.connection_mut().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&mut *db)
            .await
            .unwrap(),
        1
    );
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<?)
        INSERT INTO ephemeral_side_sessions
        SELECT printf('019f0000-0000-7000-8001-%012x',n),printf('019f0000-0000-7000-8002-%012x',n),
            printf('019f0000-0000-7000-8003-%012x',n),?,NULL,?,?,
            CASE WHEN n=1 THEN 'parent' ELSE 'other' END,'child-'||n,'active',n,n+600000,'2026-12-01','2026-12-01',NULL FROM ids")
        .bind(size).bind(service).bind(service).bind(endpoint).execute(&mut *db).await.unwrap();
    let mut counts = Vec::new();
    for (sql, index) in [
        (
            include_str!("../queries/side_sessions/next_expiry.sql"),
            "ephemeral_side_sessions_expiring",
        ),
        (
            include_str!("../queries/side_sessions/side_keeping.sql"),
            "ephemeral_side_sessions_keeping",
        ),
        (
            include_str!("../queries/side_sessions/side_due.sql"),
            "ephemeral_side_sessions_expiring",
        ),
        (
            include_str!("../queries/side_sessions/side_children.sql"),
            "ephemeral_side_sessions_by_parent",
        ),
        (
            include_str!("../queries/side_sessions/side_restart.sql"),
            "ephemeral_side_sessions_followed",
        ),
        (
            include_str!("../queries/side_sessions/side_lookup.sql"),
            "sqlite_autoindex_ephemeral_side_sessions_4",
        ),
        (
            include_str!("../queries/side_sessions/side_follow.sql"),
            "sqlite_autoindex_ephemeral_side_sessions_3",
        ),
        (
            include_str!("../queries/side_sessions/side_finish.sql"),
            "sqlite_autoindex_ephemeral_side_sessions_3",
        ),
        (
            include_str!("../queries/side_sessions/side_status.sql"),
            "sqlite_autoindex_ephemeral_side_requests_1",
        ),
        (
            include_str!("../queries/side_sessions/side_hidden_bindings.sql"),
            "sqlite_autoindex_ephemeral_side_sessions_4",
        ),
    ] {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(&mut *db)
            .await
            .unwrap();
        let plan: Vec<_> = rows
            .iter()
            .map(|row| row.get::<&str, _>("detail"))
            .collect();
        eprintln!("rows={size} {index} {plan:?}");
        assert!(
            plan.iter()
                .any(|line| line.starts_with("SEARCH ") && line.contains(index))
        );
        assert!(plan.iter().all(|line| !line.contains("TEMP B-TREE")
            && (!line.starts_with("SCAN ") || line.starts_with("SCAN item VIRTUAL TABLE"))));
    }
    let parent = decode_provider_target(service.into(), endpoint.into(), "parent".into()).unwrap();
    let child = decode_provider_target(service.into(), endpoint.into(), "child-1".into()).unwrap();
    let child_address = workspace_ids::SessionReadAddress {
        machine_id: service.parse().unwrap(),
        session_id: "child-1".parse().unwrap(),
        attachment_generation: workspace_ids::AttachmentGeneration::INITIAL,
    };
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    db.lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let take = || steps.swap(0, Ordering::Relaxed);
    assert_eq!(store.next_side_expiry_ms().await.unwrap(), Some(600001));
    counts.push(take());
    assert_eq!(
        store.due_side_sessions(600001).await.unwrap(),
        std::slice::from_ref(&child)
    );
    counts.push(take());
    assert_eq!(
        store.active_side_children(&parent).await.unwrap(),
        std::slice::from_ref(&child)
    );
    counts.push(take());
    assert_eq!(
        store
            .hidden_side_bindings(&[
                (service, endpoint, "child-1"),
                (service, endpoint, "parent")
            ])
            .await
            .unwrap(),
        [0]
    );
    counts.push(take());
    let session = store.side_session(&child).await.unwrap().unwrap();
    counts.push(take());
    store
        .set_side_followed(&session, &session.owner, &session.lease, true, 5)
        .await
        .unwrap();
    counts.push(take());
    store.restart_side_follows(6).await.unwrap();
    counts.push(take());
    let request = "019f0000-0000-7000-8008-000000000001".parse().unwrap();
    let keep_id = "019f0000-0000-7000-8008-000000000002".parse().unwrap();
    store
        .begin_side_keep(&session, &child_address, &keep_id, 7)
        .await
        .unwrap();
    counts.push(take());
    assert_eq!(
        store.pending_side_keeps().await.unwrap(),
        std::slice::from_ref(&child)
    );
    counts.push(take());
    let pending = store.side_session(&child).await.unwrap().unwrap();
    assert!(matches!(
        store
            .settle_side_keep(&pending, false, false, 8)
            .await
            .unwrap(),
        SideReceipt::KeepRefused(_)
    ));
    counts.push(take());
    let disposed = SideReceipt::Disposed;
    store
        .finish_side_session(&session, Some((&request, &disposed)), 9)
        .await
        .unwrap();
    counts.push(take());
    assert_eq!(
        store.side_receipt(&session.owner, &request).await.unwrap(),
        Some((disposed, Some(SideSessionState::Disposed)))
    );
    counts.push(take());
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    counts
}

#[tokio::test]
async fn lease_queries_seek_only_matching_sessions() {
    let before = measure(100).await;
    let after = measure(5000).await;
    eprintln!(
        "next expiry, due, parent, hidden, lookup, follow, restart, prepare, pending, rollback, dispose, receipt steps[100]={before:?} steps[5000]={after:?}"
    );
    for (small, large) in before.into_iter().zip(after) {
        assert!(small > 0 && large > 0 && large < small * 2);
    }
}

#[tokio::test]
async fn sweep_passes_a_full_page_of_damaged_due_side_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&dir.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let service = "019f0000-0000-7000-8000-000000000001";
    sqlx::query("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<65)
        INSERT INTO ephemeral_side_sessions
        SELECT printf('019f0000-0000-7000-8001-%012x',n),printf('019f0000-0000-7000-8002-%012x',n),
            printf('019f0000-0000-7000-8003-%012x',n),CASE WHEN n=65 THEN ?1 ELSE 'invalid' END,NULL,
            CASE WHEN n=1 THEN 'invalid' ELSE ?1 END,'claude-local','parent','child-'||n,'active',
            n,n+600000,'2026-12-01','2026-12-01',NULL FROM ids")
        .bind(service).execute(store.connection_mut().await.unwrap()).await.unwrap();
    let healthy =
        decode_provider_target(service.into(), "claude-local".into(), "child-65".into()).unwrap();
    let row = store.side_session(&healthy).await.unwrap().unwrap();
    assert_eq!(store.next_side_expiry_ms().await.unwrap(), Some(600065));
    let stream = store.follow_side(&row, Box::new(|| 100)).await.unwrap();
    store.restart_side_follows(101).await.unwrap();
    assert_eq!(
        store
            .side_session(&healthy)
            .await
            .unwrap()
            .unwrap()
            .lifetime,
        LeaseLifetime::Followed
    );
    drop(stream);
    assert_eq!(
        store.sweep_side_sessions(600100).await.unwrap(),
        std::slice::from_ref(&healthy)
    );
    assert_eq!(
        store
            .side_session(&healthy)
            .await
            .unwrap()
            .unwrap()
            .lifetime,
        LeaseLifetime::Disposed
    );
    assert_eq!(store.next_side_expiry_ms().await.unwrap(), None);
    assert!(store.sweep_side_sessions(600100).await.unwrap().is_empty());
}
