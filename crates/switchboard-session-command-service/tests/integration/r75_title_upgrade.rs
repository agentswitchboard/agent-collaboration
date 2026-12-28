//! R75. Open a 0.1.254 log with unmatched local renames through the real writer.
use std::sync::{Arc, Mutex};

use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_calls::{CommandAction, CommandEnding};

use crate::support::command_rig::{Rig, driver, person, session_key, workspace};

#[derive(Clone, Default)]
struct WarningLog(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for WarningLog {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

async fn legacy_log(folder: &tempfile::TempDir, titles: &[(&str, &str)]) {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(folder.path().join("session-log.sqlite"))
            .create_if_missing(true),
    )
    .await
    .expect("new log");
    sqlx::migrate!("../switchboard-session-log/migrations")
        .run_to(20261210000000, &mut db)
        .await
        .expect("0.1.254 schema");
    // The titleChanged event and its projection as written by 0.1.254 command_projection.
    for (index, (name, title)) in titles.iter().enumerate() {
        let id = |kind| format!("019abcde-f00{kind}-7a23-8b45-{index:012x}");
        sqlx::query("INSERT INTO session_headers(session_log_id,session_key,current_history_id,created_at,updated_at) VALUES (?,?,?,1,1)")
            .bind(id(1)).bind(session_key(name).as_str()).bind(id(2))
            .execute(&mut db).await.expect("header");
        sqlx::query("INSERT INTO session_histories(history_id,session_log_id,newest_event_number,next_item_place,start_may_be_missing,replaced,created_at,updated_at) VALUES (?,?,1,1,0,0,1,1)")
            .bind(id(2)).bind(id(1)).execute(&mut db).await.expect("history");
        sqlx::query("INSERT INTO session_events(event_id,history_id,event_number,format_version,encoding,request_id,event_kind,body,created_at,updated_at) VALUES (?,?,1,1,'plainJson',?,'titleChanged',?,1,1)")
            .bind(id(3)).bind(id(2)).bind(id(4)).bind(serde_json::json!({"kind":"titleChanged","title":title}).to_string())
            .execute(&mut db).await.expect("event");
        sqlx::query("INSERT INTO session_titles(title_row_id,session_log_id,title,title_event_id,title_event_number,central_published_event_number,created_at,updated_at) VALUES (?,?,?,?,1,NULL,1,1)")
            .bind(id(5)).bind(id(1)).bind(*title).bind(id(3)).execute(&mut db).await.expect("rename");
    }
    db.close().await.expect("close old log");
}

#[tokio::test]
async fn old_renames_stay_local_without_blocking_publication_or_repeating_warnings() {
    let folder = Arc::new(tempfile::tempdir().expect("log folder"));
    let long = "x".repeat(1025);
    legacy_log(
        &folder,
        &[
            ("old-long", &long),
            ("healthy", "Publish me"),
            ("old-nul", "private\0name"),
            ("bad-counter", "unreadable name"),
        ],
    )
    .await;
    let rig = Rig::open_existing(folder, Default::default()).await;
    let session = rig.add_session("old-long", Some(&workspace(1))).await;
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&rig.path))
        .await
        .expect("upgraded log");
    let damage = sqlx::query(
        "UPDATE session_titles SET title_event_number='broken' WHERE title='unreadable name'",
    )
    .execute(&mut db)
    .await
    .expect("mistyped counter");
    assert_eq!(damage.rows_affected(), 1);
    db.close().await.expect("close fixture connection");
    let warnings = WarningLog::default();
    let capture = warnings.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(move || capture.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    for _ in 0..3 {
        rig.service.publish_pending_titles().await;
    }
    assert_eq!(rig.central.publish_attempts(), 1);
    assert_eq!(
        rig.central.title_of(&session_key("healthy")).as_deref(),
        Some("Publish me")
    );
    for (name, title) in [("old-long", long.as_str()), ("old-nul", "private\0name")] {
        let local = rig
            .writer
            .latest_title(&session_key(name))
            .await
            .expect("read")
            .expect("rename");
        assert_eq!(local.title, title);
        assert_eq!(local.central_published_event_number, None);
        assert!(!local.needs_publish());
    }

    let renamed = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(
                &session,
                &rig.new_request_id(),
                CommandAction::RenameSession {
                    title: "Short".into(),
                },
            ),
        )
        .await;
    assert!(
        matches!(renamed, CommandEnding::Renamed { .. }),
        "{renamed:?}"
    );
    assert_eq!(rig.central.title_of(&session.key).as_deref(), Some("Short"));
    rig.service.publish_pending_titles().await;
    rig.service.publish_pending_titles().await;
    let log = String::from_utf8(warnings.0.lock().expect("log").clone()).expect("UTF-8");
    let lines: Vec<_> = log
        .lines()
        .filter(|line| line.contains("Skipped session titles"))
        .collect();
    assert_eq!(lines.len(), 2, "{log}");
    for (line, count) in lines.iter().zip([2, 1]) {
        assert!(
            line.contains(&format!("invalid={count}")) && line.contains("unreadable=1"),
            "{line}"
        );
        for private in [
            "old-long",
            "old-nul",
            "private",
            "bad-counter",
            "unreadable name",
            &long,
        ] {
            assert!(!line.contains(private));
        }
    }
    rig.close().await;
}
