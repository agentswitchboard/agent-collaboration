#![expect(
    clippy::unwrap_used,
    reason = "A failure to assemble the SQLite or identifier fixture fails the integration test."
)]

use std::path::Path;

use chrono::{DateTime, TimeDelta, Utc};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE,
    pending_session_admission_store::{
        NewPendingSessionAdmission, PendingSessionAdmissionError, PendingSessionAdmissionStore,
        StoredInteractiveHarness,
    },
};
use workspace_ids::SessionApprovalId;

#[path = "pending_session_admissions_model.rs"]
mod model;

fn clock_at(second: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_900_000_000 + second, 123_456_789).unwrap()
}

fn approval_id(approval: u8) -> SessionApprovalId {
    format!("019f0000-0000-7000-8000-{approval:012}")
        .parse()
        .unwrap()
}

fn pending(approval: u8, session: u8, expires_at: DateTime<Utc>) -> NewPendingSessionAdmission {
    NewPendingSessionAdmission {
        approval_id: approval_id(approval),
        agent_session_id: format!("provider-session-{session}").parse().unwrap(),
        endpoint_service_id: "019f0000-0000-7000-8000-000000000200".to_owned(),
        endpoint_id: "codex-local".to_owned(),
        harness: StoredInteractiveHarness::Codex,
        workspace_id: "019f0000-0000-7000-8000-000000000201".parse().unwrap(),
        machine_id: "019f0000-0000-7000-8000-000000000202".parse().unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000203".to_owned(),
        organization_id: "019f0000-0000-7000-8000-000000000204".to_owned(),
        expires_at,
    }
}

async fn observe(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

#[tokio::test]
async fn pending_admission_replacement_rolls_back_both_keys_and_reopens() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let older = pending(1, 1, clock_at(10));
    let target = pending(2, 2, clock_at(20));
    store.upsert(&older, clock_at(0)).await.unwrap();
    store.upsert(&target, clock_at(1)).await.unwrap();
    let original_rows = store.list().await.unwrap();
    let original_id = original_rows.first().unwrap().pending_admission_id;

    let mut observer = observe(&path).await;
    sqlx::query(
        "CREATE TRIGGER refuse_pending_update BEFORE UPDATE ON pending_session_admissions
         BEGIN SELECT RAISE(ABORT, 'injected write refusal'); END",
    )
    .execute(&mut observer)
    .await
    .unwrap();
    let moved = pending(1, 2, clock_at(30));
    assert!(matches!(
        store.upsert(&moved, clock_at(2)).await,
        Err(PendingSessionAdmissionError::Storage(_))
    ));
    assert_eq!(store.list().await.unwrap(), original_rows);
    sqlx::query("DROP TRIGGER refuse_pending_update")
        .execute(&mut observer)
        .await
        .unwrap();
    observer.close().await.unwrap();

    store.upsert(&moved, clock_at(2)).await.unwrap();
    store.upsert(&moved, clock_at(-1)).await.unwrap();
    store.close().await.unwrap();
    let mut reopened = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let rows = reopened.list().await.unwrap();
    let [row] = rows.as_slice() else {
        panic!("expected one row, got {}", rows.len());
    };
    assert_eq!(row.pending_admission_id, original_id);
    assert_eq!(row.pending_admission_id.get_version_num(), 7);
    assert_eq!(row.created_at, clock_at(0));
    assert_eq!(row.updated_at, clock_at(2));
    assert_eq!(row.approval_id, moved.approval_id);
    assert_eq!(row.agent_session_id, moved.agent_session_id);
    assert_eq!(row.endpoint_service_id, moved.endpoint_service_id);
    assert_eq!(row.endpoint_id, moved.endpoint_id);
    assert_eq!(row.harness, moved.harness);
    assert_eq!(row.workspace_id, moved.workspace_id);
    assert_eq!(row.machine_id, moved.machine_id);
    assert_eq!(row.enrollment_id, moved.enrollment_id);
    assert_eq!(row.organization_id, moved.organization_id);
    assert_eq!(row.expires_at, moved.expires_at);
}

#[tokio::test]
async fn pending_admission_order_and_expiry_preserve_exact_nanoseconds() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let cutoff = clock_at(10);
    let expires_now = pending(1, 1, cutoff);
    let expires_later = pending(2, 2, cutoff + TimeDelta::nanoseconds(1));
    let expires_earlier = pending(3, 3, cutoff - TimeDelta::nanoseconds(1));

    store.upsert(&expires_later, clock_at(2)).await.unwrap();
    store.upsert(&expires_now, clock_at(1)).await.unwrap();
    store.upsert(&expires_earlier, clock_at(1)).await.unwrap();
    let rows = store.list().await.unwrap();
    let [first, second, third] = rows.as_slice() else {
        panic!("expected three rows, got {}", rows.len());
    };
    assert_eq!(first.created_at, clock_at(1));
    assert_eq!(second.created_at, clock_at(1));
    assert!(first.pending_admission_id < second.pending_admission_id);
    assert_eq!(third.approval_id, expires_later.approval_id);
    assert_eq!(store.prune_expired(cutoff).await.unwrap(), 2);
    assert_eq!(store.prune_expired(cutoff).await.unwrap(), 0);
    assert_eq!(store.list().await.unwrap(), std::slice::from_ref(third));
}

#[tokio::test]
async fn pending_admission_invalid_write_leaves_existing_work_intact() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = PendingSessionAdmissionStore::open(&path).await.unwrap();
    store
        .upsert(&pending(1, 1, clock_at(30)), clock_at(0))
        .await
        .unwrap();
    let committed = store.list().await.unwrap();
    type InvalidWriteCase = (&'static str, fn(&mut NewPendingSessionAdmission));
    let invalid_writes: [InvalidWriteCase; 5] = [
        ("endpoint_service_id", |write| {
            write.endpoint_service_id.push('\0')
        }),
        ("endpoint_id", |write| {
            write.endpoint_id = "codex local".to_owned()
        }),
        ("enrollment_id", |write| {
            write.enrollment_id = "invalid".to_owned()
        }),
        ("organization_id", |write| {
            write.organization_id = "invalid".to_owned()
        }),
        ("expires_at", |write| {
            write.expires_at = DateTime::<Utc>::MAX_UTC
        }),
    ];

    for (field, invalidate) in invalid_writes {
        let mut write = pending(2, 1, clock_at(30));
        invalidate(&mut write);
        assert!(
            matches!(
                store.upsert(&write, clock_at(1)).await,
                Err(PendingSessionAdmissionError::Invalid(actual)) if actual == field
            ),
            "expected to reject {field}"
        );
        assert_eq!(store.list().await.unwrap(), committed);
    }
}

#[tokio::test]
async fn pending_admission_read_rejects_each_damaged_field() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = PendingSessionAdmissionStore::open(&path).await.unwrap();
    let mut observer = observe(&path).await;
    let write = pending(1, 1, clock_at(30));
    let corruptions = [
        (
            "pending_admission_id",
            "019f0000-0000-4000-8000-000000000205",
        ),
        ("approval_id", "not an approval"),
        ("agent_session_id", ""),
        ("endpoint_service_id", "with whitespace"),
        ("endpoint_id", "bad_endpoint"),
        ("harness", "Codex"),
        ("workspace_id", "not a workspace"),
        ("machine_id", "not a machine"),
        ("enrollment_id", "not an enrollment"),
        ("organization_id", "not an organization"),
        ("expires_at", "1900-01-01"),
        ("created_at", "2030-03-17T17:46:40Z"),
        ("updated_at", "1900-01-01T00:00:00.000000000Z"),
    ];

    for (field, bad_value) in corruptions {
        sqlx::query("DELETE FROM pending_session_admissions")
            .execute(&mut observer)
            .await
            .unwrap();
        store.upsert(&write, clock_at(0)).await.unwrap();
        // The column comes from the fixed fixture table above.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE pending_session_admissions SET {field} = ?"
        )))
        .bind(bad_value)
        .execute(&mut observer)
        .await
        .unwrap();
        store
            .upsert(&pending(2, 2, clock_at(30)), clock_at(1))
            .await
            .unwrap();
        let rows = store.list().await.unwrap();
        assert_eq!(rows.len(), 1, "{field}");
        assert_eq!(rows[0].approval_id, approval_id(2), "{field}");
        assert_eq!(
            store.prune_expired(clock_at(30)).await.unwrap(),
            1,
            "{field}"
        );
        assert!(store.list().await.unwrap().is_empty());
        let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM pending_session_admissions")
            .fetch_one(&mut observer)
            .await
            .unwrap();
        assert_eq!(remaining, 1, "damaged {field} must remain");
    }

    sqlx::query(
        "UPDATE pending_session_admissions
         SET updated_at = created_at, harness = CAST(harness AS BLOB)",
    )
    .execute(&mut observer)
    .await
    .unwrap();
    store
        .upsert(&pending(2, 2, clock_at(30)), clock_at(1))
        .await
        .unwrap();
    let rows = store.list().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].approval_id, approval_id(2));
}
