use acp_provider_adapters::antigravity_topology_a::{
    Action, MergeError, MergeMode, MergeReport, MergeRequest, TOPOLOGY_A_SHARED_ENTRIES,
    merge_profile_to_shared,
};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};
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
    fs::write(src.join("history.jsonl"), "2\n3\n4\n1\n5\n").unwrap();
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
    assert_eq!(preview.plan.source_lines_appended, 3);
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
    assert_eq!(
        report.preserved_private_entries,
        preview.preserved_private_entries
    );
    assert_eq!(report.preserved_private_entries.len(), private.len());
    for path in private {
        assert!(
            report
                .preserved_private_entries
                .contains(&std::path::PathBuf::from(path.split('/').next().unwrap()))
        );
    }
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
        b"1\n2\n3\n4\n5\n"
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

#[tokio::test]
async fn split_skills_refuse_preview_and_apply_before_backup() {
    use acp_provider_adapters::antigravity_topology_a::TopologyAError;
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request(&tmp.path().canonicalize().unwrap());
    let profile = req.profile_home.join(".gemini/antigravity-cli");
    let config = req.router_root.join("config/skills");
    let shared = req.shared_app_data_dir.join("skills");
    for dir in [&profile, &shared, &config] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(config.join("native"), "keep").unwrap();
    fs::write(shared.join("older"), "original").unwrap();
    symlink(&config, profile.join("skills")).unwrap();
    for mode in [MergeMode::DryRun, MergeMode::Apply] {
        req.mode = mode;
        let result = merge_profile_to_shared(req.clone()).await;
        assert!(matches!(
            result,
            Err(MergeError::Topology(TopologyAError::UnmigratedExistingData { entries }))
                if entries == [profile.join("skills")]
        ));
        assert!(!req.backup_dir.exists());
        assert_eq!(fs::read_link(profile.join("skills")).unwrap(), config);
        assert_eq!(fs::read_dir(&profile).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&req.shared_app_data_dir).unwrap().count(), 1);
        assert_eq!(fs::read(config.join("native")).unwrap(), b"keep");
        assert_eq!(fs::read(shared.join("older")).unwrap(), b"original");
    }
}
#[tokio::test]
async fn merge_uses_only_the_native_skills_directory() {
    for source_link in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let mut req = request(tmp.path());
        let data = req.profile_home.join(".gemini/antigravity-cli");
        let shared = req.shared_app_data_dir.clone();
        let config = tmp.path().join("config/skills");
        let script = "skills/demo/scripts/run.sh";
        fs::create_dir_all(&config).unwrap();
        fs::create_dir_all(data.join("conversations")).unwrap();
        fs::write(data.join("conversations/chat"), "legacy").unwrap();
        let link = if source_link {
            data.join("skills")
        } else {
            fs::create_dir_all(&shared).unwrap();
            fs::create_dir_all(data.join("skills/demo/scripts")).unwrap();
            fs::write(data.join(script), "run").unwrap();
            fs::set_permissions(data.join(script), fs::Permissions::from_mode(0o755)).unwrap();
            shared.join("skills")
        };
        symlink(tmp.path(), &link).unwrap();
        assert!(merge_profile_to_shared(req.clone()).await.is_err());
        assert!(!req.backup_dir.exists());
        fs::remove_file(&link).unwrap();
        symlink(&config, &link).unwrap();
        req.mode = MergeMode::DryRun;
        let preview = merge_profile_to_shared(req.clone()).await.unwrap();
        assert!(!req.backup_dir.exists());
        if source_link {
            assert_eq!(
                preview.plan.actions[Path::new("skills")],
                Action::AlreadyLinked
            );
        } else {
            fs::create_dir_all(config.join("demo/scripts")).unwrap();
            fs::write(config.join("demo/scripts/run.sh"), "collision").unwrap();
            assert!(matches!(
                merge_profile_to_shared(req.clone()).await,
                Err(MergeError::TargetCollisions { .. })
            ));
            fs::remove_file(config.join("demo/scripts/run.sh")).unwrap();
        }
        req.mode = MergeMode::Apply;
        merge_profile_to_shared(req.clone()).await.unwrap();
        for root in [&data, &shared] {
            assert_eq!(
                root.join("skills").canonicalize().unwrap(),
                config.canonicalize().unwrap()
            );
        }
        if !source_link {
            for file in [
                req.backup_dir.join("raw").join(script),
                config.join("demo/scripts/run.sh"),
            ] {
                assert_eq!(fs::read(&file).unwrap(), b"run");
                assert_eq!(
                    file.metadata().unwrap().permissions().mode() & 0o7777,
                    0o755
                );
            }
        }
    }
}
#[tokio::test]
async fn refuse_hard_links_and_identical_database_with_one_wal() {
    let tmp = tempfile::tempdir().unwrap();
    let req = request(tmp.path());
    let src = req
        .profile_home
        .join(".gemini/antigravity-cli/conversations");
    let target = req.shared_app_data_dir.join("conversations");
    for root in [&src, &target] {
        fs::create_dir_all(root).unwrap();
        fs::write(root.join("same.db"), "same").unwrap();
    }
    fs::hard_link(src.join("same.db"), tmp.path().join("alias")).unwrap();
    assert!(matches!(
        merge_profile_to_shared(req.clone()).await,
        Err(MergeError::UnsafeEntry(_))
    ));
    fs::remove_file(tmp.path().join("alias")).unwrap();
    for root in [&src, &target] {
        fs::write(root.join("same.db-wal"), "pending").unwrap();
        assert!(
            matches!(merge_profile_to_shared(req.clone()).await,Err(MergeError::TargetCollisions{collisions}) if collisions.iter().any(|c|c.reason=="SQLite sidecar conflict"))
        );
        fs::remove_file(root.join("same.db-wal")).unwrap();
        assert!(!req.backup_dir.exists());
    }
}
