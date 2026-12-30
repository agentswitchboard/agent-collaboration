use super::*;
use std::os::unix::fs::symlink;
const ID: &str = "01960000-0000-7000-8000-000000000003";

#[test]
fn busy_reader_prevents_truncation_then_database_alone_has_the_committed_turn() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("conversations");
    fs::create_dir(&folder).unwrap();
    let path = folder.join(format!("{ID}.db"));
    let writer = Connection::open(&path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE turns (text TEXT);")
        .unwrap();
    let reader = Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT * FROM turns;").unwrap();
    writer
        .execute_batch("INSERT INTO turns VALUES ('committed');")
        .unwrap();
    drop(writer);
    assert!(matches!(
        quiesce_conversation_wal(root.path(), ID),
        Err(ConversationCheckpointError::Busy)
    ));
    reader.execute_batch("ROLLBACK").unwrap();
    quiesce_conversation_wal(root.path(), ID).unwrap();
    assert_eq!(
        fs::metadata(folder.join(format!("{ID}.db-wal")))
            .unwrap()
            .len(),
        0
    );
    let copy = root.path().join("copy.db");
    fs::copy(path, &copy).unwrap();
    let turn: String = Connection::open(copy)
        .unwrap()
        .query_row("SELECT text FROM turns", [], |r| r.get(0))
        .unwrap();
    assert_eq!(turn, "committed");
}

#[test]
fn never_creates_a_missing_database_or_follows_a_link() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("conversations");
    fs::create_dir(&folder).unwrap();
    let path = folder.join(format!("{ID}.db"));
    assert!(quiesce_conversation_wal(root.path(), ID).is_err());
    assert!(!path.exists());
    assert!(matches!(
        quiesce_conversation_wal(root.path(), "../outside"),
        Err(ConversationCheckpointError::InvalidId)
    ));
    let outside = root.path().join("outside");
    fs::write(&outside, "unchanged").unwrap();
    symlink(&outside, &path).unwrap();
    assert!(matches!(
        quiesce_conversation_wal(root.path(), ID),
        Err(ConversationCheckpointError::UnsafePath)
    ));
    fs::remove_file(&path).unwrap();
    fs::write(&path, "").unwrap();
    symlink(&outside, folder.join(format!("{ID}.db-wal"))).unwrap();
    assert!(matches!(
        quiesce_conversation_wal(root.path(), ID),
        Err(ConversationCheckpointError::UnsafePath)
    ));
    assert_eq!(fs::read_to_string(outside).unwrap(), "unchanged");
}
