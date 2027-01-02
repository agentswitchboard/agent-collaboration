use acp_provider_adapters::antigravity_chat_migration::{ChatMigration, MigrationError, holders};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{collections::BTreeMap, fs, os::unix::fs::symlink, path::PathBuf};
use uuid::Uuid;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const CHAT: &str = "01890f2e-7b4c-7cc0-98c4-000000000021";
fn id(index: u128) -> Uuid {
    Uuid::from_u128(0x01890f2e7b4c7cc098c4000000000000 + index)
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Fixture operations propagate errors and exact byte comparisons must fail at the test site."
)]
async fn staged_checkpoint_preserves_original_wal_bytes_and_rollback_recovers_them() -> TestResult {
    use sqlx::sqlite::SqliteJournalMode;
    let p = Profiles::new().await?;
    let m = p.migration(1, 2, 30)?;
    let database = m.database(id(1))?;
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&database)
            .journal_mode(SqliteJournalMode::Wal)
            .pragma("wal_autocheckpoint", "0"),
    )
    .await?;
    sqlx::query("INSERT INTO messages VALUES ('in wal')")
        .execute(&mut connection)
        .await?;
    let paths = [
        database.clone(),
        database.with_extension("db-wal"),
        database.with_extension("db-shm"),
    ];
    let originals = paths.iter().map(fs::read).collect::<Result<Vec<_>, _>>()?;
    assert!(fs::metadata(database.with_extension("db-wal"))?.len() > 0);
    connection.close().await?;
    // Recreate the closed, uncheckpointed file set left by a worker death.
    for (file, bytes) in paths.iter().zip(&originals) {
        fs::write(file, bytes)?;
    }
    let journal = m.backup(10).await?;
    for (file, bytes) in paths.iter().zip(&originals) {
        assert_eq!(&fs::read(file)?, bytes);
    }
    m.move_chat(&journal)?;
    let mut dest =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(m.database(id(2))?))
            .await?;
    let messages: Vec<String> = sqlx::query_scalar("SELECT body FROM messages ORDER BY rowid")
        .fetch_all(&mut dest)
        .await?;
    assert_eq!(messages, ["first turn", "in wal"]);
    dest.close().await?;
    m.rollback(&journal)?;
    for (file, bytes) in paths.iter().zip(&originals) {
        assert_eq!(&fs::read(file)?, bytes);
    }
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "The fixture propagates IO errors and independently checks each refusal."
)]
async fn media_unknown_artifacts_and_corrupt_database_refuse_before_moving() -> TestResult {
    let p = Profiles::new().await?;
    let m = p.migration(1, 2, 31)?;
    let media = p.data(1).join("media_cas");
    fs::create_dir(&media)?;
    fs::write(media.join("attachment"), "shared")?;
    assert!(matches!(
        m.preflight(),
        Err(MigrationError::UnsupportedMediaCasFiles)
    ));
    fs::remove_file(media.join("attachment"))?;
    let unknown = p.data(1).join(format!("{CHAT}.future"));
    fs::write(&unknown, "test")?;
    assert!(matches!(
        m.preflight(),
        Err(MigrationError::UnknownChatArtifact)
    ));
    fs::remove_file(unknown)?;
    fs::write(m.database(id(1))?, b"not SQLite")?;
    assert!(matches!(
        m.backup(11).await,
        Err(MigrationError::DatabaseCorrupt)
    ));
    assert_eq!(fs::read(m.database(id(1))?)?, b"not SQLite");
    assert!(!m.database(id(2))?.exists());
    Ok(())
}
struct Profiles {
    root: tempfile::TempDir,
    homes: BTreeMap<Uuid, PathBuf>,
}
impl Profiles {
    async fn new() -> TestResult<Self> {
        let root = tempfile::tempdir()?;
        let mut homes = BTreeMap::new();
        for n in 1..=3 {
            let home = root
                .path()
                .canonicalize()?
                .join(format!("antigravity-accounts/{}/home", id(n)));
            for part in ["conversations", "annotations", "brain"] {
                fs::create_dir_all(home.join(".gemini/antigravity-cli").join(part))?;
            }
            homes.insert(id(n), home);
        }
        let profiles = Self { root, homes };
        let source = profiles.data(1);
        let database = source.join(format!("conversations/{CHAT}.db"));
        let mut conn = SqliteConnection::connect_with(
            &SqliteConnectOptions::new()
                .filename(&database)
                .create_if_missing(true),
        )
        .await?;
        sqlx::query("CREATE TABLE messages(body TEXT)")
            .execute(&mut conn)
            .await?;
        sqlx::query("INSERT INTO messages VALUES ('first turn')")
            .execute(&mut conn)
            .await?;
        conn.close().await?;
        fs::create_dir(source.join("brain").join(CHAT))?;
        fs::write(source.join("brain").join(CHAT).join("plan"), b"retained")?;
        fs::write(source.join("annotations").join(CHAT), b"annotation")?;
        Ok(profiles)
    }
    fn data(&self, n: u128) -> PathBuf {
        self.root.path().join(format!(
            "antigravity-accounts/{}/home/.gemini/antigravity-cli",
            id(n)
        ))
    }
    fn migration(&self, a: u128, b: u128, op: u128) -> TestResult<ChatMigration> {
        Ok(ChatMigration::new(
            self.root.path(),
            &self.homes,
            id(a),
            id(b),
            CHAT,
            id(op),
        )?)
    }
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup errors propagate while assertions identify the violated contract."
)]
async fn repeated_moves_keep_a_direct_star_and_rollback_restores_the_previous_star() -> TestResult {
    let p = Profiles::new().await?;
    let brain = |n| p.data(n).join("brain").join(CHAT);
    let database = |n| p.data(n).join(format!("conversations/{CHAT}.db"));
    let annotation = |n| p.data(n).join("annotations").join(CHAT);
    let original = fs::read(database(1))?;
    for (a, b, op) in [(1, 2, 11), (2, 1, 12), (1, 2, 13), (2, 3, 14)] {
        let m = p.migration(a, b, op)?;
        let journal = m.backup(42).await?;
        assert_eq!(fs::read(database(a))?, original);
        m.move_chat(&journal)?;
        assert_eq!(fs::read_link(brain(a))?, brain(b));
        assert_eq!(fs::read(brain(1).join("plan"))?, b"retained");
        assert!(!database(a).exists());
        assert!(database(b).is_file());
    }
    assert_eq!(fs::read_link(brain(1))?, brain(3));
    fs::write(annotation(1), b"prior")?;
    let m = p.migration(3, 1, 15)?;
    let journal = m.backup(50).await?;
    m.move_chat(&journal)?;
    assert_eq!(fs::read(annotation(1))?, b"annotation");
    assert_eq!(fs::read_link(brain(2))?, brain(1));
    m.rollback(&journal)?;
    m.rollback(&journal)?;
    assert_eq!(fs::read(annotation(1))?, b"prior");
    assert_eq!(fs::read_link(brain(1))?, brain(3));
    assert_eq!(fs::read_link(brain(2))?, brain(3));
    assert_eq!(fs::read(database(3))?, original);
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup errors propagate while assertions identify the violated contract."
)]
async fn collision_and_backup_tamper_leave_both_profiles_intact() -> TestResult {
    let p = Profiles::new().await?;
    let m = p.migration(1, 2, 11)?;
    let database = m.database(id(1))?;
    let target = m.database(id(2))?;
    let before = fs::read(&database)?;
    fs::write(&target, b"other")?;
    assert!(matches!(
        m.preflight(),
        Err(MigrationError::TargetCollision)
    ));
    assert_eq!(fs::read(&target)?, b"other");
    fs::remove_file(&target)?;
    let journal = m.backup(40).await?;
    let staged = p.root.path().join(format!(
        "backups/session-account-switch/{CHAT}/{}/staged/conversations/{CHAT}.db",
        id(11)
    ));
    fs::write(staged, b"damaged")?;
    assert!(matches!(
        m.move_chat(&journal),
        Err(MigrationError::BackupFailed)
    ));
    assert_eq!(fs::read(&database)?, before);
    assert!(!target.exists());
    symlink(p.root.path(), p.data(2).join("brain").join(CHAT))?;
    assert!(matches!(
        m.preflight(),
        Err(MigrationError::UnsafeProfilePath)
    ));
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Setup errors propagate while assertions identify the violated contract."
)]
async fn real_open_db_is_visible_until_close() -> TestResult {
    let p = Profiles::new().await?;
    let file = p.migration(1, 2, 12)?.database(id(1))?;
    let mut conn =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&file)).await?;
    let message: String = sqlx::query_scalar("SELECT body FROM messages")
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(message, "first turn");
    assert!(
        holders::open_holders(&file)
            .await?
            .contains(&std::process::id())
    );
    conn.close().await?;
    assert!(holders::open_holders(&file).await?.is_empty());
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Check retained backup identities after real file operations."
)]
async fn repeated_rollbacks_retain_five_verified_snapshots() -> TestResult {
    let p = Profiles::new().await?;
    for op in 11..19 {
        let m = p.migration(1, 2, op)?;
        let journal = m.backup(i64::try_from(op)?).await?;
        m.move_chat(&journal)?;
        m.rollback(&journal)?;
        m.retain_recent_backups()?;
    }
    for op in 11..19 {
        assert_eq!(p.migration(1, 2, op)?.backup_path().exists(), op >= 14);
    }
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Check the on-disk staging directories after real backup failure and retention."
)]
async fn failed_backup_and_interrupted_staging_are_cleaned_without_removing_current_work()
-> TestResult {
    let profiles = Profiles::new().await?;
    let migration = profiles.migration(1, 2, 51)?;
    fs::write(migration.database(id(1))?, b"invalid SQLite")?;
    assert!(matches!(
        migration.backup(1).await,
        Err(MigrationError::DatabaseCorrupt)
    ));
    let backup = migration.backup_path();
    let parent = backup.parent().expect("backup root");
    let current = parent.join(format!(".{}.partial", id(51)));
    assert!(!current.exists());
    let stale = parent.join(format!(".{}.partial", id(50)));
    fs::create_dir(&stale)?;
    fs::write(stale.join("manifest.tmp"), b"interrupted")?;
    fs::create_dir(&current)?;
    migration.retain_recent_backups()?;
    assert!(!stale.exists());
    assert!(current.is_dir());
    Ok(())
}

#[tokio::test]
async fn shared_chat_switch_preserves_files_and_still_checks_sqlite() {
    let p = Profiles::new().await.unwrap();
    let shared = p.root.path().canonicalize().unwrap().join("shared");
    fs::rename(p.data(1), &shared).unwrap();
    fs::create_dir(p.data(1)).unwrap();
    fs::create_dir(shared.join("media_cas")).unwrap();
    fs::write(shared.join("media_cas/image"), "media").unwrap();
    let m = p
        .migration(1, 2, 70)
        .unwrap()
        .with_shared_app_data_dir(Some(shared.clone()))
        .unwrap();
    for n in [1, 2] {
        for sub in ["brain", "annotations", "conversations", "media_cas"] {
            let path = p.data(n).join(sub);
            if path.exists() {
                fs::remove_dir(&path).unwrap();
            }
            symlink(shared.join(sub), path).unwrap();
        }
        if n == 1 {
            assert!(matches!(
                m.preflight(),
                Err(MigrationError::UnsafeProfilePath)
            ));
        }
    }
    let other = p.root.path().join("outside");
    fs::create_dir(&other).unwrap();
    for expected in [None, Some(other)] {
        let untrusted = p
            .migration(1, 2, 72)
            .unwrap()
            .with_shared_app_data_dir(expected)
            .unwrap();
        assert!(matches!(
            untrusted.preflight(),
            Err(MigrationError::UnsafeProfilePath)
        ));
        assert!(matches!(
            untrusted.database(id(1)),
            Err(MigrationError::UnsafeProfilePath)
        ));
    }
    let journal = m.preflight().unwrap();
    assert_eq!(journal, Default::default());
    let db = shared.join(format!("conversations/{CHAT}.db"));
    assert_eq!(m.database(id(2)).unwrap(), db);
    let bytes = fs::read(&db).unwrap();
    let alias = p.data(1).join(format!("conversations/{CHAT}.db"));
    let held = fs::File::open(&alias).unwrap();
    assert!(
        holders::open_holders(&alias)
            .await
            .unwrap()
            .contains(&std::process::id())
    );
    let clock = router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH);
    assert!(
        !holders::quiesce(&alias, None, &clock, std::time::Duration::ZERO)
            .await
            .unwrap()
    );
    drop(held);
    assert_eq!(m.backup(42).await.unwrap(), journal);
    assert_eq!(
        fs::read(m.backup_path().join(format!("raw/conversations/{CHAT}.db"))).unwrap(),
        bytes
    );
    m.move_chat(&journal).unwrap();
    m.rollback(&journal).unwrap();
    m.finish_committed_move(&journal).unwrap();
    assert_eq!(fs::read(&db).unwrap(), bytes);
    assert_eq!(
        fs::read(shared.join("brain").join(CHAT).join("plan")).unwrap(),
        b"retained"
    );
    assert_eq!(
        fs::read(shared.join("annotations").join(CHAT)).unwrap(),
        b"annotation"
    );
    assert_eq!(
        fs::read_dir(shared.join("conversations")).unwrap().count(),
        1
    );
    fs::write(db, "broken").unwrap();
    assert!(matches!(
        p.migration(1, 2, 71)
            .unwrap()
            .with_shared_app_data_dir(Some(shared))
            .unwrap()
            .backup(43)
            .await,
        Err(MigrationError::DatabaseCorrupt)
    ));
    for sub in ["brain", "annotations", "conversations", "media_cas"] {
        let path = p.data(2).join(sub);
        fs::remove_file(&path).unwrap();
        let other = p.root.path().join("other").join(sub);
        fs::create_dir_all(&other).unwrap();
        symlink(other, path).unwrap();
    }
    assert!(matches!(
        m.preflight(),
        Err(MigrationError::UnsafeProfilePath)
    ));
    assert!(m.rollback(&journal).is_err());
}
