use super::{CodexSessionInventory, SessionId, SessionInventory, SessionInventoryAnswer};
use collaboration_protocol::SessionRef;
use collaboration_runtime::{
    CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse, CodexCatalogue,
    NativeControlBackend, NativeGenerationGate, UnmaterializedThreadHolder,
};
use futures_util::future::BoxFuture;
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::Path, sync::Arc};

#[tokio::test]
async fn large_catalog_lookup_needs_only_the_active_thread_key() {
    let home = tempfile::tempdir().unwrap();
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    // Omit the page index and listing columns so a return to pagination cannot pass.
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, first_user_message TEXT);
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM ids WHERE n < 20000)
         INSERT INTO threads SELECT printf('019f0000-0000-7000-8000-%012d', n),
             n = 2, printf('%03072d', n) FROM ids;",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    let inventory = CodexSessionInventory::new(
        collaboration_runtime::NativeControlBackend::shared_for_test(
            home.path(),
            NativeGenerationGate::default(),
        ),
        Arc::new(UnmaterializedThreadHolder::new()),
    );
    for (number, expected) in [
        (1, SessionInventoryAnswer::Complete(1)),
        (2, SessionInventoryAnswer::AtLeast(0)),
        (20001, SessionInventoryAnswer::AtLeast(0)),
    ] {
        let id: SessionId = format!("019f0000-0000-7000-8000-{number:012}")
            .parse()
            .unwrap();
        assert_eq!(inventory.lookup_session(&id).await, expected, "{number}");
        let plan = sqlx::query(
            "EXPLAIN QUERY PLAN SELECT 1 FROM threads WHERE id = ? AND archived = 0 LIMIT 1",
        )
        .bind(id.as_str())
        .fetch_all(&mut connection)
        .await
        .unwrap();
        let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
        assert!(
            details.iter().any(|line| line
                .contains("SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)")),
            "{details:?}"
        );
        assert!(
            !details.iter().any(|line| line.contains("SCAN threads")),
            "{details:?}"
        );
    }
    connection.close().await.unwrap();
}

/// Two Codex folders, and an account whose server is stopped.
struct StoppedAccount {
    shared: NativeControlBackend,
    account: tempfile::TempDir,
}
impl CodexBackendDirectory for StoppedAccount {
    fn shared(&self) -> &NativeControlBackend {
        &self.shared
    }
    fn for_session<'a>(
        &'a self,
        _: &'a SessionRef,
        purpose: CodexBackendUse,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        assert_eq!(purpose, CodexBackendUse::Observe, "a lookup starts nothing");
        Box::pin(std::future::ready(Err(CodexBackendRefusal::NotRunning)))
    }
    fn running_account(&self, _: uuid::Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        Err(CodexBackendRefusal::NotRunning)
    }
    fn catalogues(&self) -> BoxFuture<'_, std::io::Result<Vec<CodexCatalogue>>> {
        let folder = |home: &Path, account| CodexCatalogue {
            codex_home: home.to_owned(),
            account,
            label: None,
        };
        Box::pin(std::future::ready(Ok(vec![
            folder(&self.shared.codex_home, None),
            folder(self.account.path(), Some(uuid::Uuid::now_v7())),
        ])))
    }
}

async fn store_thread(home: &Path, id: &str) {
    let options = SqliteConnectOptions::new()
        .filename(home.join("state_5.sqlite"))
        .create_if_missing(true);
    let mut catalogue = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER)")
        .execute(&mut catalogue)
        .await
        .unwrap();
    sqlx::query("INSERT INTO threads VALUES (?, 0)")
        .bind(id)
        .execute(&mut catalogue)
        .await
        .unwrap();
    catalogue.close().await.unwrap();
}

/// A message to a session of an account whose server is stopped finds its recipient in the
/// account's folder. A folder that cannot be read leaves an unknown id open, never absent.
#[tokio::test]
async fn a_session_of_a_stopped_account_is_found_in_its_folder() {
    let home = tempfile::tempdir().unwrap();
    let [owned, managed, unknown] = [1, 2, 3].map(|number| {
        format!("019f0000-0000-7000-8000-{number:012}")
            .parse::<SessionId>()
            .unwrap()
    });
    let account = tempfile::tempdir().unwrap();
    let broken = account.path().join("state_5.sqlite");
    store_thread(home.path(), owned.as_str()).await;
    store_thread(account.path(), managed.as_str()).await;
    let servers: Arc<dyn CodexBackendDirectory> = Arc::new(StoppedAccount {
        shared: NativeControlBackend::shared_for_test(home.path(), NativeGenerationGate::default()),
        account,
    });
    let inventory =
        CodexSessionInventory::new(servers, Arc::new(UnmaterializedThreadHolder::new()));
    for (id, expected) in [(&owned, 1), (&managed, 1), (&unknown, 0)] {
        let answer = inventory.lookup_session(id).await;
        assert_eq!(answer, SessionInventoryAnswer::Complete(expected));
    }
    std::fs::write(broken, "not a database").unwrap();
    let answer = inventory.lookup_session(&owned).await;
    assert_eq!(answer, SessionInventoryAnswer::Complete(1));
    let answer = inventory.lookup_session(&unknown).await;
    assert_eq!(answer, SessionInventoryAnswer::AtLeast(0));
}
