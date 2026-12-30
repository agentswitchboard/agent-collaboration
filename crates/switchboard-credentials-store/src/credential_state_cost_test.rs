//! Check the point reads and reconnect scan with unrelated closed credentials.
use super::{CREDENTIALS_DATABASE, CredentialsStore, session_credential_write};
use crate::{SessionCredentialStoreError, StoredCredentialState};
use sqlx::Row;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

async fn measure_credential_work(history: i64) -> [usize; 6] {
    let root = tempfile::tempdir().unwrap();
    let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    let write = session_credential_write();
    store.save_session_credential(&write, 1).await.unwrap();
    let seeded=sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
       INSERT INTO session_credentials(central_session_id,machine_id,organization_id,enrollment_id,
           workspace_id,agent_program,endpoint_service_id,endpoint_id,agent_session_id,
           secret_sealed,created_at,updated_at,desired_state,closed_at_ms)
       SELECT printf('019abcde-f001-7a23-8b44-%012x',i),machine_id,organization_id,
           '019abcde-f001-7a23-8b45-6789abcdef99', workspace_id,agent_program,endpoint_service_id,endpoint_id,
           'before-'||i,secret_sealed,1,2,'closed',2
       FROM ids CROSS JOIN session_credentials WHERE central_session_id=?")
       .bind(history).bind(write.central_session_id().as_str()).execute(store.connection_mut().await.unwrap()).await.unwrap();
    assert_eq!(seeded.rows_affected(), u64::try_from(history).unwrap());
    for (query, index) in [
        (
            include_str!("queries/session_desired_state_by_id.sql"),
            "session_credentials_address_idx",
        ),
        (
            include_str!("queries/read_desired_state_for_update.sql"),
            "sqlite_autoindex_session_credentials_1",
        ),
        (
            include_str!("queries/set_session_desired_state.sql"),
            "sqlite_autoindex_session_credentials_1",
        ),
        (
            include_str!("queries/closed_session_credentials.sql"),
            "session_credentials_closed_by_enrollment",
        ),
    ] {
        let explanation = format!("EXPLAIN QUERY PLAN {query}");
        let rows = sqlx::query(sqlx::AssertSqlSafe(explanation))
            .fetch_all(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let details = rows
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{index} {details:?}");
        assert!(
            details
                .iter()
                .any(|line| line.starts_with("SEARCH ") && line.contains(index)),
            "{details:?}"
        );
        assert!(
            details
                .iter()
                .all(|line| !line.contains("TEMP B-TREE") && !line.starts_with("SCAN ")),
            "{details:?}"
        );
    }
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let measured = || steps.swap(0, Ordering::Relaxed);
    let closed = StoredCredentialState::Closed { closed_at_ms: 5 };
    let target = write.central_session_id();
    assert!(
        store
            .set_session_desired_state(target, 1, closed, 5)
            .await
            .unwrap()
    );
    let close = measured();
    assert_eq!(
        store
            .session_desired_state_by_id(write.agent_session_id())
            .await
            .unwrap(),
        Some(closed)
    );
    let lookup = measured();
    assert_eq!(
        store
            .session_desired_state_by_id(&"unknown".parse().unwrap())
            .await
            .unwrap(),
        None
    );
    let miss = measured();
    let unknown = "019abcde-f001-7a23-8b47-6789abcdef25".parse().unwrap();
    assert!(
        !store
            .set_session_desired_state(&unknown, 1, closed, 5)
            .await
            .unwrap()
    );
    let close_miss = measured();
    let rows = store
        .closed_session_credentials(write.enrollment_id())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].central_session_id, *target);
    let catch_up = measured();
    assert!(
        store
            .set_session_desired_state(target, 1, StoredCredentialState::Open, 6)
            .await
            .unwrap()
    );
    let reopen = measured();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    let results = [close, lookup, miss, close_miss, catch_up, reopen];
    eprintln!(
        "credential rows={history} steps [close,lookup,miss,close_miss,catch_up,reopen] = {results:?}"
    );
    results
}

#[tokio::test]
async fn closed_credentials_in_other_enrollments_do_not_scale_desired_state_work() {
    let small = measure_credential_work(100).await;
    let large = measure_credential_work(5000).await;
    for (before, after) in small.into_iter().zip(large) {
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "100={small:?}, 5000={large:?}"
        );
    }
}

#[tokio::test]
async fn credential_changes_preserve_closure_and_rollback_after_archive() {
    let root = tempfile::tempdir().unwrap();
    let mut store = CredentialsStore::open(&root.path().join(CREDENTIALS_DATABASE))
        .await
        .unwrap();
    let write = session_credential_write();
    store.save_session_credential(&write, 1).await.unwrap();
    let closed = StoredCredentialState::Closed { closed_at_ms: 2 };
    let target = write.central_session_id();
    let mut changes = store.subscribe_commits();
    assert!(
        store
            .set_session_desired_state(target, 1, closed, 2)
            .await
            .unwrap()
    );
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    assert!(
        store
            .set_session_desired_state(target, 1, closed, 3)
            .await
            .unwrap()
    );
    assert!(!changes.has_changed().unwrap());
    let rotated = store
        .replace_unconfirmed_recovery_credential(&write, 4)
        .await
        .unwrap();
    assert_eq!(rotated.desired_state, closed);
    let reattached = write.clone().with_attachment_generation(2).unwrap();
    let saved = store
        .upsert_authorized_session_credential(&reattached, 5)
        .await
        .unwrap();
    assert_eq!(saved.desired_state, closed);
    assert!(
        store
            .set_session_desired_state(target, 2, StoredCredentialState::Archived, 6)
            .await
            .unwrap()
    );
    changes.borrow_and_update();
    for state in [StoredCredentialState::Open, closed] {
        assert!(matches!(
            store.set_session_desired_state(target, 2, state, 7).await,
            Err(SessionCredentialStoreError::TransitionConflict)
        ));
    }
    assert!(!changes.has_changed().unwrap());
    assert_eq!(
        store
            .lookup_session_credential_by_central_id(target)
            .await
            .unwrap()
            .unwrap()
            .desired_state,
        StoredCredentialState::Archived
    );
}
