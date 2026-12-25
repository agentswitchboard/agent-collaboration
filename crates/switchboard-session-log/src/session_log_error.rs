//! What can go wrong with the log's file, kept apart from refusals of one request.

use crate::event_codec::SessionLogDecodeError;

/// A stored text kind that did not decode to any known variant.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("stored {column} holds an unknown value")]
pub struct UnknownStoredKind {
    pub column: &'static str,
}

/// The kind of store trouble a failed save or read met (R48).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLogTrouble {
    /// Another connection holds the lock; the save may be retried for a bounded time (A19).
    Busy,
    /// The disk or the file's size cap is full.
    Full,
    /// The file is damaged or is not a database. Nothing is deleted or replaced.
    Damaged,
    /// Any other failure of the file or the connection.
    Io,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionLogStoreError {
    #[error("the session log is unavailable ({trouble:?}): {source}")]
    Store {
        trouble: SessionLogTrouble,
        source: sqlx::Error,
    },
    #[error("the session log's schema could not be applied: {0}")]
    Migration(sqlx::migrate::MigrateError),
    #[error(transparent)]
    UnknownKind(UnknownStoredKind),
    #[error("a saved event could not be read: {0}")]
    Decode(SessionLogDecodeError),
    #[error("a saved row is not valid: {0}")]
    InvalidRow(&'static str),
}

/// The scope in which a failed operation can be isolated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLogFault {
    RowFault,
    FileFault,
}

impl From<sqlx::Error> for SessionLogStoreError {
    fn from(error: sqlx::Error) -> Self {
        Self::from_sqlx(error)
    }
}

impl SessionLogStoreError {
    #[must_use]
    pub fn fault(&self) -> SessionLogFault {
        match self {
            Self::UnknownKind(_) | Self::Decode(_) | Self::InvalidRow(_) => {
                SessionLogFault::RowFault
            }
            Self::Store { source, .. }
                if matches!(
                    source,
                    sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_)
                ) || primary_code(source) == Some(SQLITE_CONSTRAINT) =>
            {
                SessionLogFault::RowFault
            }
            Self::Migration(_) | Self::Store { .. } => SessionLogFault::FileFault,
        }
    }

    pub(crate) fn row_reason(&self) -> &'static str {
        match self {
            Self::InvalidRow(reason) => reason,
            Self::UnknownKind(kind) => kind.column,
            Self::Decode(_) => "unreadable event",
            Self::Store { source, .. } if primary_code(source) == Some(SQLITE_CONSTRAINT) => {
                "constraint"
            }
            Self::Store { .. } => "invalid column type",
            Self::Migration(_) => "migration",
        }
    }

    pub(crate) fn from_sqlx(source: sqlx::Error) -> Self {
        Self::Store {
            trouble: classify(&source),
            source,
        }
    }

    pub(crate) fn from_migration(source: sqlx::migrate::MigrateError) -> Self {
        Self::Migration(source)
    }

    /// The trouble readers are told about; decode and row errors read as a damaged file.
    #[must_use]
    pub fn trouble(&self) -> SessionLogTrouble {
        match self {
            Self::Store { trouble, .. } => *trouble,
            Self::Migration(_) | Self::UnknownKind(_) | Self::Decode(_) | Self::InvalidRow(_) => {
                SessionLogTrouble::Damaged
            }
        }
    }
}

// SQLite primary result codes: https://sqlite.org/rescode.html
const SQLITE_BUSY: i64 = 5;
const SQLITE_LOCKED: i64 = 6;
const SQLITE_CORRUPT: i64 = 11;
const SQLITE_FULL: i64 = 13;
const SQLITE_CONSTRAINT: i64 = 19;
const SQLITE_NOTADB: i64 = 26;

fn primary_code(error: &sqlx::Error) -> Option<i64> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .and_then(|code| code.parse::<i64>().ok())
        .map(|code| code & 0xff)
}

fn classify(error: &sqlx::Error) -> SessionLogTrouble {
    // Extended result codes carry the primary code in their low byte.
    match primary_code(error).unwrap_or_default() {
        SQLITE_BUSY | SQLITE_LOCKED => SessionLogTrouble::Busy,
        SQLITE_FULL => SessionLogTrouble::Full,
        SQLITE_CORRUPT | SQLITE_NOTADB => SessionLogTrouble::Damaged,
        _ => SessionLogTrouble::Io,
    }
}
