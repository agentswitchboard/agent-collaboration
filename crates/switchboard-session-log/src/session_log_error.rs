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
    /// The file is damaged or is not a database, or the row in question cannot be read.
    /// Nothing is deleted or replaced. [`SessionLogStoreError::fault`] tells the two apart.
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

/// How far one failure reaches (T-0076, T-0077).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionLogFault {
    /// One stored row or one request: a value that cannot be read, a row that is missing, or a
    /// broken constraint.
    Row,
    /// The file or its connection: nothing can be read or saved for anyone.
    File,
}

impl From<sqlx::Error> for SessionLogStoreError {
    fn from(source: sqlx::Error) -> Self {
        Self::from_sqlx(source)
    }
}

impl SessionLogStoreError {
    /// Whether this belongs to one row or to the whole file.
    #[must_use]
    pub fn fault(&self) -> SessionLogFault {
        match self {
            Self::UnknownKind(_) | Self::Decode(_) | Self::InvalidRow(_) => SessionLogFault::Row,
            Self::Store { source, .. } if row_fault_detail(source).is_some() => {
                SessionLogFault::Row
            }
            Self::Store { .. } | Self::Migration(_) => SessionLogFault::File,
        }
    }

    pub(crate) fn from_sqlx(source: sqlx::Error) -> Self {
        Self::Store {
            trouble: classify(&source),
            source,
        }
    }

    pub(crate) fn from_migration(source: sqlx::migrate::MigrateError) -> Self {
        match source {
            sqlx::migrate::MigrateError::Execute(inner) => Self::from_sqlx(inner),
            other => Self::Migration(other),
        }
    }

    /// A field or category safe to log without any stored values or driver diagnostics.
    #[must_use]
    pub fn safe_log_detail(&self) -> &'static str {
        match self {
            Self::InvalidRow(field) => field,
            Self::UnknownKind(kind) => kind.column,
            Self::Decode(_) => "decode",
            Self::Migration(_) => "migration",
            Self::Store { source, .. } => row_fault_detail(source).unwrap_or("store"),
        }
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

/// SQLite's primary result code. Extended codes carry it in their low byte.
fn primary_code(error: &sqlx::Error) -> Option<i64> {
    let code = error.as_database_error()?.code()?.parse::<i64>().ok()?;
    Some(code & 0xff)
}

/// What was wrong with one row, or `None` when the failure is not about one row.
fn row_fault_detail(error: &sqlx::Error) -> Option<&'static str> {
    match error {
        sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => Some("column type"),
        sqlx::Error::RowNotFound => Some("missing row"),
        error if primary_code(error) == Some(SQLITE_CONSTRAINT) => Some("constraint"),
        _ => None,
    }
}

fn classify(error: &sqlx::Error) -> SessionLogTrouble {
    if row_fault_detail(error).is_some() {
        return SessionLogTrouble::Damaged;
    }
    let Some(code) = primary_code(error) else {
        return SessionLogTrouble::Io;
    };
    match code {
        SQLITE_BUSY | SQLITE_LOCKED => SessionLogTrouble::Busy,
        SQLITE_FULL => SessionLogTrouble::Full,
        SQLITE_CORRUPT | SQLITE_NOTADB => SessionLogTrouble::Damaged,
        _ => SessionLogTrouble::Io,
    }
}

#[cfg(test)]
#[path = "session_log_error_test.rs"]
mod tests;
