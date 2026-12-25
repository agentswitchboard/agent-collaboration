use super::{Path, ProviderOperationStore, SessionRef};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

pub(super) const DAMAGED_SESSION: &str = "019f0000-0000-7000-8000-100000000002";

pub(super) async fn seed_damaged_pin(
    root: &Path,
    store: &mut ProviderOperationStore,
    good: &SessionRef,
) {
    let mut damaged = store.session_record(good).await.unwrap().unwrap();
    damaged.target.session_id = DAMAGED_SESSION.to_owned().try_into().unwrap();
    store.record_session(&damaged).await.unwrap();
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("provider.sqlite")),
    )
    .await
    .unwrap();
    let updated = sqlx::query(
        "UPDATE provider_session_records SET work_roots_json='malformed' WHERE target_session_id=?",
    )
    .bind(DAMAGED_SESSION)
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(updated.rows_affected(), 1);
    db.close().await.unwrap();
}
