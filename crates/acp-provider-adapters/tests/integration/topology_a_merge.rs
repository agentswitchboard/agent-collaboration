use acp_provider_adapters::antigravity_topology_a::{
    Action, MergeError, MergeMode, MergeReport, MergeRequest, TOPOLOGY_A_SHARED_ENTRIES,
    merge_profile_to_shared,
};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use std::{fs, os::unix::fs::symlink, path::Path};
const CHAT: &str = "01890f2e-7b4c-7cc0-98c4-000000000021";
fn request(root: &Path) -> MergeRequest {
    MergeRequest {
        router_root: root.into(),
        profile_home: root.join("profile"),
        shared_app_data_dir: root.join("shared"),
        backup_dir: root.join("backup"),
        operation_id: uuid::Uuid::from_u128(0x01890f2e7b4c7cc098c4000000000022),
        mode: MergeMode::Apply,
    }
}
#[tokio::test]
async fn merge_preserves_private_data_redirects_and_wal() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path());
    let src = req.profile_home.join(".gemini/antigravity-cli");
    let target = req.shared_app_data_dir.clone();
    for name in [
        "brain",
        "conversations",
        "annotations",
        "implicit",
        "media_cas",
        "knowledge",
        "skills",
        "chapter_titles",
        "plugin_data",
    ] {
        fs::create_dir_all(src.join(name)).unwrap();
        fs::write(src.join(name).join("example"), name).unwrap();
    }
    let private = [
        "antigravity-oauth-token",
        "settings.json",
        "conversation_summaries.db",
        "installation_id",
        "jetski_state.pbtxt",
        "mcp/item",
        "daemon/item",
        "log/item",
        "cache/item",
        "crashes/item",
    ];
    for name in private {
        let path = src.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "private").unwrap();
    }
    fs::create_dir_all(target.join("brain").join(CHAT)).unwrap();
    fs::write(target.join("brain/example"), "brain").unwrap();
    fs::write(target.join("history.jsonl"), "1\n2").unwrap();
    fs::write(src.join("history.jsonl"), "2\n3\n").unwrap();
    let alias = src.join("brain").join(CHAT);
    let owner = tmp.path().join("owner/brain");
    fs::create_dir_all(owner.join(CHAT)).unwrap();
    symlink(owner.join(CHAT), &alias).unwrap();
    assert!(matches!(
        merge_profile_to_shared(req.clone()).await,
        Err(MergeError::UnexpectedSymlink { .. })
    ));
    fs::rename(&owner, owner.with_file_name("prior")).unwrap();
    symlink(target.join("brain"), owner).unwrap();
    let db = src.join("conversations/test.db");
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&db)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .pragma("wal_autocheckpoint", "0"),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE events(value TEXT)")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO events VALUES ('in WAL')")
        .execute(&mut conn)
        .await
        .unwrap();
    let raw = [
        db.clone(),
        db.with_extension("db-wal"),
        db.with_extension("db-shm"),
    ]
    .map(|p| {
        let bytes = fs::read(&p).unwrap();
        (p, bytes)
    });
    conn.close().await.unwrap();
    for (path, bytes) in &raw {
        fs::write(path, bytes).unwrap();
    }
    req.mode = MergeMode::DryRun;
    let preview = merge_profile_to_shared(req.clone()).await.unwrap();
    assert_eq!(preview.plan.wal_count, 1);
    assert_eq!(preview.plan.source_lines_appended, 1);
    assert_eq!(
        preview.plan.actions[Path::new("brain/example")],
        Action::IdenticalSkip
    );
    assert!(!req.backup_dir.exists());
    assert_eq!(fs::read(target.join("history.jsonl")).unwrap(), b"1\n2");
    for (path, bytes) in &raw {
        assert_eq!(&fs::read(path).unwrap(), bytes);
    }
    req.mode = MergeMode::Apply;
    let report = merge_profile_to_shared(req.clone()).await.unwrap();
    assert_eq!(report.plan, preview.plan);
    assert_eq!(report.plan.redirects.len(), 1);
    let recorded: MergeReport =
        serde_json::from_slice(&fs::read(req.backup_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(recorded, report);
    for (path, bytes) in raw {
        assert_eq!(
            fs::read(
                req.backup_dir
                    .join("raw/conversations")
                    .join(path.file_name().unwrap())
            )
            .unwrap(),
            bytes
        );
    }
    for name in TOPOLOGY_A_SHARED_ENTRIES {
        assert_eq!(
            fs::read_link(src.join(name)).unwrap(),
            target.canonicalize().unwrap().join(name)
        );
    }
    assert!(!alias.is_symlink() && alias.is_dir());
    for name in private {
        assert_eq!(fs::read(src.join(name)).unwrap(), b"private");
        assert!(!target.join(name).exists());
    }
    assert_eq!(
        fs::read(target.join("history.jsonl")).unwrap(),
        b"1\n2\n3\n"
    );
    assert!(!target.join("conversations/test.db-wal").exists());
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(target.join("conversations/test.db")),
    )
    .await
    .unwrap();
    let value: String = sqlx::query_scalar("SELECT value FROM events")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(value, "in WAL");
    db.close().await.unwrap();
}
#[tokio::test]
async fn refuse_holders_collisions_and_corrupt_databases() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(tmp.path());
    let src = req.profile_home.join(".gemini/antigravity-cli");
    let target = req.shared_app_data_dir.clone();
    for root in [&src, &target] {
        fs::create_dir_all(root.join("brain")).unwrap();
        for name in ["brain/x", "brain/y.db"] {
            fs::write(root.join(name), root.as_os_str().as_encoded_bytes()).unwrap();
        }
    }
    let held = fs::File::open(src.join("brain/x")).unwrap();
    for mode in [MergeMode::DryRun, MergeMode::Apply] {
        req.mode = mode;
        assert!(matches!(
            merge_profile_to_shared(req.clone()).await,
            Err(MergeError::ActiveHolders { .. })
        ));
    }
    drop(held);
    assert!(
        matches!(merge_profile_to_shared(req.clone()).await,Err(MergeError::TargetCollisions{collisions}) if collisions.len()==2)
    );
    assert!(!req.backup_dir.exists());
    fs::rename(&target, tmp.path().join("old")).unwrap();
    assert!(matches!(
        merge_profile_to_shared(req).await,
        Err(MergeError::DatabaseCorrupt(_))
    ));
    assert!(!target.exists());
    assert!(!src.join("brain").is_symlink());
}
