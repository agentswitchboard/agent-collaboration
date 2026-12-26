//! The session log's file: how it is opened and forced, and the stored kinds checked on decode.

use std::{path::Path, str::FromStr, time::Duration};

use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};

use crate::session_log_error::{SessionLogStoreError, UnknownStoredKind};

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A19's allowance for waiting on a lock held by another connection, about 250 ms in all
/// (unmeasured until A12).
pub(crate) const A19_LOCK_ALLOWANCE: Duration = Duration::from_millis(250);

/// How many save attempts the writer makes against a busy file before it reports busy.
pub const BUSY_ATTEMPTS_WITHIN_A19: u32 = 5;

/// How long one save attempt waits on another connection's lock before it reports busy:
/// [`BUSY_ATTEMPTS_WITHIN_A19`] attempts together stay within A19's allowance.
const BUSY_WAIT: Duration = Duration::from_millis(50);
/// [`BUSY_WAIT`] as the pragma that sets it on an open connection.
const SET_SAVE_BUSY_WAIT: &str = "PRAGMA busy_timeout = 50";
const _: () = assert!(
    BUSY_WAIT.as_millis() == 50,
    "SET_SAVE_BUSY_WAIT names BUSY_WAIT"
);
const _: () = assert!(
    match BUSY_WAIT.checked_mul(BUSY_ATTEMPTS_WITHIN_A19) {
        Some(total) => total.as_millis() <= A19_LOCK_ALLOWANCE.as_millis(),
        None => false,
    },
    "the save attempts together stay within A19's allowance"
);

fn writer_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .pragma("fullfsync", "ON")
        .pragma("checkpoint_fullfsync", "ON")
}

/// Reconnect without creating a missing database or rerunning setup.
pub(crate) async fn reconnect_writer(
    path: &Path,
) -> Result<SqliteConnection, SessionLogStoreError> {
    let options = writer_options(path)
        .create_if_missing(false)
        .busy_timeout(BUSY_WAIT);
    SqliteConnection::connect_with(&options)
        .await
        .map_err(SessionLogStoreError::from_sqlx)
}

/// Open or create the session log with the same durability policy used on reconnect.
pub(crate) async fn open_writer_connection(
    path: &Path,
    migrator: &sqlx::migrate::Migrator,
) -> Result<SqliteConnection, SessionLogStoreError> {
    let options = writer_options(path)
        .create_if_missing(true)
        // Opening applies the schema in one attempt, so it may wait A19's whole allowance.
        .busy_timeout(A19_LOCK_ALLOWANCE);
    let mut connection = SqliteConnection::connect_with(&options)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    // `run_direct` on one transaction, as the Router's other stores do: the schema applies
    // whole or not at all, and the future stays `Send` for the Host's startup.
    let mut transaction = connection
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    migrator
        .run_direct(None, &mut *transaction, false)
        .await
        .map_err(SessionLogStoreError::from_migration)?;
    transaction
        .commit()
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    // Every later save waits one attempt's share; the writer retries within A19.
    sqlx::query(SET_SAVE_BUSY_WAIT)
        .execute(&mut connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(connection)
}

/// The durability settings the open connection actually reports, read back from SQLite.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogDurability {
    pub journal_mode: String,
    /// SQLite's numeric synchronous level; 2 is FULL.
    pub synchronous: i64,
    pub fullfsync: bool,
    pub checkpoint_fullfsync: bool,
}

pub(crate) async fn read_durability(
    connection: &mut SqliteConnection,
) -> Result<SessionLogDurability, SessionLogStoreError> {
    let journal_mode: String = sqlx::query_scalar("PRAGMA journal_mode")
        .fetch_one(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let synchronous: i64 = sqlx::query_scalar("PRAGMA synchronous")
        .fetch_one(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let fullfsync: i64 = sqlx::query_scalar("PRAGMA fullfsync")
        .fetch_one(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    let checkpoint_fullfsync: i64 = sqlx::query_scalar("PRAGMA checkpoint_fullfsync")
        .fetch_one(&mut *connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
    Ok(SessionLogDurability {
        journal_mode,
        synchronous,
        fullfsync: fullfsync == 1,
        checkpoint_fullfsync: checkpoint_fullfsync == 1,
    })
}

macro_rules! stored_kind {
    ($(#[$attribute:meta])* $name:ident ($column:literal) { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$attribute])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            #[must_use]
            pub const fn as_stored(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
        }

        impl FromStr for $name {
            type Err = UnknownStoredKind;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(UnknownStoredKind { column: $column }),
                }
            }
        }
    };
}

stored_kind! {
    /// Where an item stands in the view.
    ItemState ("session_items.item_state") {
        Open => "open",
        Finished => "finished",
        Interrupted => "interrupted",
    }
}

stored_kind! {
    /// Where a turn stands.
    TurnState ("session_turns.turn_state") {
        Open => "open",
        Ended => "ended",
        Interrupted => "interrupted",
    }
}

stored_kind! {
    /// The local state of an approval wait (R49).
    WaitLocalState ("approval_waits.local_state") {
        Open => "open",
        Closed => "closed",
        Interrupted => "interrupted",
    }
}

stored_kind! {
    /// How a draft row applies to the text before it (R46).
    DraftLayout ("session_drafts.layout") {
        Replace => "replace",
        Append => "append",
    }
}

stored_kind! {
    /// Which open part of an item a draft journal holds.
    DraftPart ("session_drafts.part_key") {
        Text => "text",
        ToolOutput => "toolOutput",
    }
}

stored_kind! {
    /// How a draft row's text is encoded.
    DraftEncoding ("session_drafts.encoding") {
        Utf8 => "utf8",
    }
}

stored_kind! {
    /// Whose words a search entry holds (R36).
    SearchSpeaker ("session_search_entries.speaker") {
        Person => "person",
        Agent => "agent",
        ToolRequest => "toolRequest",
    }
}

pub(crate) fn decode_kind<T: FromStr<Err = UnknownStoredKind>>(
    value: &str,
) -> Result<T, SessionLogStoreError> {
    value.parse().map_err(SessionLogStoreError::UnknownKind)
}

#[cfg(test)]
#[path = "schema_test.rs"]
mod tests;

#[cfg(test)]
#[path = "schema_upgrade_test.rs"]
pub(crate) mod upgrade;
