use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_machine_core_store::{
    MACHINE_LOCAL_DATABASE,
    workspace_default_store::{
        CanonicalFolder, ClearDefault, WorkspaceDefaultError, WorkspaceDefaultScope,
        WorkspaceDefaultStore,
    },
};

#[tokio::test]
async fn d136_workspace_preferences_are_durable_scoped_and_validated() {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = WorkspaceDefaultStore::open(&db).await.unwrap();
    let mac = WorkspaceDefaultScope::Mac;
    let folder = WorkspaceDefaultScope::Folder(
        CanonicalFolder::try_from(root.path().canonicalize().unwrap().display().to_string())
            .unwrap(),
    );
    let first = "019f0000-0000-7000-8000-000000000701".parse().unwrap();
    let second = "019f0000-0000-7000-8000-000000000702".parse().unwrap();
    let created = "2030-03-17T17:46:40Z".parse().unwrap();
    let updated = "2030-03-17T17:46:41Z".parse().unwrap();
    assert_eq!(store.read().await.unwrap().mac, None);
    store.set(&mac, &first, created).await.unwrap();
    store.set(&folder, &first, created).await.unwrap();
    let mut observer = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db))
        .await
        .unwrap();
    let read =
        "SELECT default_id,created_at,updated_at FROM workspace_defaults WHERE folder_path IS NULL";
    let before: (String, String, String) =
        sqlx::query_as(read).fetch_one(&mut observer).await.unwrap();
    store.set(&mac, &second, updated).await.unwrap();
    let after: (String, String, String) =
        sqlx::query_as(read).fetch_one(&mut observer).await.unwrap();
    assert_eq!(before.0, after.0);
    assert_eq!(before.1, after.1);
    assert!(before.2 < after.2);
    sqlx::query("CREATE TRIGGER refuse_update AFTER UPDATE ON workspace_defaults BEGIN SELECT RAISE(ABORT,'rollback'); END").execute(&mut observer).await.unwrap();
    assert!(matches!(
        store.set(&mac, &first, updated).await,
        Err(WorkspaceDefaultError::Storage(_))
    ));
    store.close().await.unwrap();
    let mut reopened = WorkspaceDefaultStore::open(&db).await.unwrap();
    let rows = reopened.read().await.unwrap();
    assert_eq!(rows.mac, Some(second));
    assert_eq!(rows.folders.first().unwrap().1, first);
    assert_eq!(
        reopened.clear(&folder).await.unwrap(),
        ClearDefault::Cleared
    );
    assert_eq!(reopened.clear(&folder).await.unwrap(), ClearDefault::NotSet);
    sqlx::query("DROP TRIGGER refuse_update")
        .execute(&mut observer)
        .await
        .unwrap();
    sqlx::query("UPDATE workspace_defaults SET workspace_id='damaged'")
        .execute(&mut observer)
        .await
        .unwrap();
    reopened.set(&folder, &first, created).await.unwrap();
    let rows = reopened.read().await.unwrap();
    assert_eq!(rows.mac, None);
    assert_eq!(rows.folders.len(), 1);
    assert_eq!(rows.folders[0].1, first);
    sqlx::query("UPDATE workspace_defaults SET folder_path=CAST(folder_path AS BLOB) WHERE folder_path IS NOT NULL").execute(&mut observer).await.unwrap();
    reopened.set(&mac, &first, created).await.unwrap();
    let rows = reopened.read().await.unwrap();
    assert_eq!(rows.mac, Some(first));
    assert!(rows.folders.is_empty());
    reopened.close().await.unwrap();
    observer.close().await.unwrap();
}
