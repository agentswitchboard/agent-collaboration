use super::{ACTIVE_THREAD_SQL, StoredThreadCatalog};
use crate::{
    StoredThreadProvider, StoredThreadQuery, StoredThreadRoot, StoredThreadSort, StoredThreadSource,
};
use sqlx::{Connection, Row, SqliteConnection, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn active_membership_matches_unfiltered_pages_and_seeks_by_id() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, rollout_path TEXT,
          cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT,
          thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT,
          preview TEXT, first_user_message TEXT, created_at_ms INTEGER, updated_at_ms INTEGER);
         CREATE INDEX idx_threads_created_at_ms ON threads(created_at_ms DESC, id DESC);",
    )
    .execute(&mut writer)
    .await
    .unwrap();
    let listing = StoredThreadCatalog::open(home.path()).await.unwrap();
    let catalog = StoredThreadCatalog::open_for_recipient_lookup(home.path())
        .await
        .unwrap();
    for (reader, expected_ms) in [(&listing, 0_i64), (&catalog, 250)] {
        let timeout: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&reader.pool)
            .await
            .unwrap();
        assert_eq!(timeout, expected_ms);
    }
    let all = StoredThreadQuery {
        root: StoredThreadRoot::Any,
        provider: StoredThreadProvider::Any,
        source: StoredThreadSource::All,
        sort: StoredThreadSort::Created,
        page_size: 100,
        cursor: None,
        query: None,
    };
    assert!(listing.read_page(&all).await.unwrap().is_empty());
    assert!(!catalog.contains_active_thread("missing").await.unwrap());
    sqlx::query(
        "INSERT INTO threads (id, archived, thread_source) VALUES
        ('active', 0, 'subagent'), ('archived', 1, 'user')",
    )
    .execute(&mut writer)
    .await
    .unwrap();
    for (provider, expected) in [
        ("codex-router", true),
        ("codex-router-debug", cfg!(debug_assertions)),
        ("other", false),
    ] {
        sqlx::query("UPDATE threads SET model_provider=?")
            .bind(provider)
            .execute(&mut writer)
            .await
            .unwrap();
        assert_eq!(catalog.uses_router("active").await.unwrap(), expected);
        assert!(!catalog.uses_router("archived").await.unwrap());
    }
    let page = listing.read_page(&all).await.unwrap();
    for (id, expected) in [("active", true), ("archived", false), ("missing", false)] {
        assert_eq!(
            page.iter().any(|row| row.get::<String, _>("id") == id),
            expected
        );
        assert_eq!(
            catalog.contains_active_thread(id).await.unwrap(),
            expected,
            "{id}"
        );
    }
    let plan = sqlx::QueryBuilder::<sqlx::Sqlite>::new("EXPLAIN QUERY PLAN ")
        .push(ACTIVE_THREAD_SQL)
        .build()
        .bind("missing")
        .fetch_all(&catalog.pool)
        .await
        .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    assert!(
        details
            .iter()
            .any(|line| line
                .contains("SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)")),
        "{details:?}"
    );
    assert!(
        !details.iter().any(|line| line.contains("SCAN threads")),
        "{details:?}"
    );
    listing.close().await;
    catalog.close().await;
    writer.close().await.unwrap();
}

#[tokio::test]
async fn resume_record_is_exact_and_indexed_on_filled_catalogs() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.path().join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let reader = StoredThreadCatalog::open(home.path()).await.unwrap();
    assert!(reader.resume_record("1").await.is_err());
    sqlx::raw_sql("CREATE TABLE threads(id TEXT PRIMARY KEY, archived INTEGER, approval_mode TEXT, sandbox_policy TEXT, cwd TEXT)").execute(&mut writer).await.unwrap();
    let mut baseline: Option<Vec<usize>> = None;
    for size in [100_i64, 5000] {
        sqlx::query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?)
            INSERT OR IGNORE INTO threads SELECT CAST(i AS TEXT), i%2, 'untrusted', '{}', '/work' FROM n")
            .bind(size).execute(&mut writer).await.unwrap();
        assert!(reader.resume_record("missing").await.unwrap().is_none());
        assert!(reader.resume_record("1").await.unwrap().unwrap().archived);
        let key = size.to_string();
        let mut work = Vec::new();
        for (id, found) in [(key.as_str(), true), ("missing", false)] {
            let (steps, row) = measure(&reader, reader.resume_record(id)).await;
            assert_eq!(row.is_some(), found);
            work.push(steps);
            let (steps, flag) = measure(&reader, reader.archived(id)).await;
            assert_eq!(flag, found.then_some(false));
            work.push(steps);
        }
        println!(
            "{size} rows, VM steps [resume hit, archive hit, resume miss, archive miss] {work:?}"
        );
        if let Some(small) = baseline {
            for (late, early) in work.iter().zip(small) {
                assert!(*late < 2 * early);
            }
        }
        baseline = Some(work);
        let record = reader.resume_record(&key).await.unwrap().unwrap();
        assert!(!record.archived);
        assert_eq!(record.approval_mode, "untrusted");
        assert_eq!(record.sandbox_policy, "{}");
        assert_eq!(record.cwd.as_deref(), Some("/work"));
        assert_eq!(
            StoredThreadCatalog::archived_at(home.path(), "1")
                .await
                .unwrap(),
            Some(true)
        );
        for query in [super::RESUME_SQL, super::ARCHIVE_SQL] {
            let plan = sqlx::QueryBuilder::<sqlx::Sqlite>::new("EXPLAIN QUERY PLAN ")
                .push(query)
                .build()
                .bind(&key)
                .fetch_all(&reader.pool)
                .await
                .unwrap();
            let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
            println!("{size} rows {query} {details:?}");
            assert_eq!(
                details,
                ["SEARCH threads USING INDEX sqlite_autoindex_threads_1 (id=?)"]
            );
        }
    }
    sqlx::query("UPDATE threads SET archived=2 WHERE id='1'")
        .execute(&mut writer)
        .await
        .unwrap();
    assert!(reader.resume_record("1").await.is_err());
    reader.close().await;
}

async fn measure<T>(
    reader: &StoredThreadCatalog,
    call: impl Future<Output = Result<T, sqlx::Error>>,
) -> (usize, T) {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let steps = Arc::new(AtomicUsize::new(0));
    let meter = steps.clone();
    reader
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            meter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let result = call.await.unwrap();
    reader
        .pool
        .acquire()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    let count = steps.load(Ordering::Relaxed);
    assert!(count > 0);
    (count, result)
}
