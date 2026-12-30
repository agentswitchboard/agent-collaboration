//! Checkpoint one stopped Antigravity worker's conversation in place.
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
    time::Duration,
};

#[derive(Debug, thiserror::Error)]
pub enum ConversationCheckpointError {
    #[error("invalid Antigravity conversation id")]
    InvalidId,
    #[error("unsafe Antigravity conversation path")]
    UnsafePath,
    #[error("cannot inspect Antigravity conversation")]
    Inspect(#[from] std::io::Error),
    #[error("Antigravity conversation is still busy")]
    Busy,
    #[error("Antigravity conversation is not a WAL database")]
    NotWal,
    #[error("cannot checkpoint Antigravity conversation")]
    Sqlite(#[from] rusqlite::Error),
}

/// Run on a blocking worker after stopping the source program, under its profile lock.
/// The caller must keep it stopped until the database has been consumed.
pub fn quiesce_conversation_wal(
    app_data_dir: &Path,
    conversation_id: &str,
) -> Result<(), ConversationCheckpointError> {
    use ConversationCheckpointError as Error;
    let id = uuid::Uuid::parse_str(conversation_id).map_err(|_| Error::InvalidId)?;
    if id.hyphenated().to_string() != conversation_id {
        return Err(Error::InvalidId);
    }
    if !app_data_dir.is_absolute() || app_data_dir.components().any(|c| c == Component::ParentDir) {
        return Err(Error::UnsafePath);
    }
    let directory = app_data_dir.join("conversations");
    let resolved = directory.canonicalize()?;
    // macOS exposes its system temporary directories under these two aliases.
    let expected = if cfg!(target_os = "macos")
        && (directory.starts_with("/var") || directory.starts_with("/tmp"))
    {
        Path::new("/private").join(directory.strip_prefix("/").map_err(|_| Error::UnsafePath)?)
    } else {
        directory
    };
    if resolved != expected {
        return Err(Error::UnsafePath);
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        match fs::symlink_metadata(resolved.join(format!("{id}.db{suffix}"))) {
            Ok(meta) if meta.is_file() && meta.nlink() == 1 => {}
            Ok(_) => return Err(Error::UnsafePath),
            Err(error) if error.kind() == ErrorKind::NotFound && !suffix.is_empty() => {}
            Err(error) => return Err(error.into()),
        }
    }
    let connection = Connection::open_with_flags(
        resolved.join(format!("{id}.db")),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(Duration::ZERO)?;
    let (busy, pages, written): (i64, i64, i64) =
        connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    match (busy, pages, written) {
        (0, 0, 0) => Ok(()),
        (0, -1, -1) => Err(Error::NotWal),
        _ => Err(Error::Busy),
    }
}

#[cfg(test)]
#[path = "conversation_wal_test.rs"]
mod tests;
