//! Keychain-free, read-only enrollment metadata lookup on `credentials.sqlite`.

use std::{io, path::Path};

use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use workspace_ids::MachineId;

use crate::{
    CREDENTIALS_DATABASE, EnrollmentRowCorruption, StoredEnrollmentRowMetadata,
    credentials_store::LEGACY_MACHINE_LOCAL_DATABASE,
    private_file_guard::{
        FileIdentity, PrivateFileError, confirm_read_identity, verify_existing_database_for_read,
    },
};

/// A read found no database, no identity, or metadata on the durable identity.
#[derive(Debug)]
pub enum MachineEnrollmentMetadataRow {
    DatabaseAbsent,
    MachineAbsent,
    Found {
        machine_id: MachineId,
        enrollment: StoredEnrollmentRowMetadata,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum EnrollmentMetadataReadError {
    #[error("could not inspect the credentials database")]
    Filesystem(#[from] io::Error),
    #[error(transparent)]
    Query(EnrollmentMetadataQueryError),
    #[error("the credentials database is busy or locked. Try again")]
    Busy(#[source] sqlx::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum EnrollmentMetadataQueryError {
    #[error("could not read the credentials database")]
    Sqlite(#[from] sqlx::Error),
    #[error("stored enrollment metadata is corrupt")]
    Corrupt(#[from] EnrollmentRowCorruption),
}

impl From<EnrollmentMetadataQueryError> for EnrollmentMetadataReadError {
    fn from(error: EnrollmentMetadataQueryError) -> Self {
        match error {
            EnrollmentMetadataQueryError::Sqlite(source) if is_sqlite_busy_or_locked(&source) => {
                Self::Busy(source)
            }
            other => Self::Query(other),
        }
    }
}

fn is_sqlite_busy_or_locked(error: &sqlx::Error) -> bool {
    const SQLITE_PRIMARY_CODE_MASK: u32 = 0xff;
    const SQLITE_BUSY: u32 = 5;
    const SQLITE_LOCKED: u32 = 6;
    error
        .as_database_error()
        .and_then(|error| error.code())
        .and_then(|code| code.parse::<u32>().ok())
        .is_some_and(|code| matches!(code & SQLITE_PRIMARY_CODE_MASK, SQLITE_BUSY | SQLITE_LOCKED))
}

/// Reads one SQLite snapshot without creating a root, database, or row, running
/// migrations, changing journal mode, or issuing a write transaction.
pub async fn read_machine_enrollment_row(
    database: &Path,
) -> Result<MachineEnrollmentMetadataRow, EnrollmentMetadataReadError> {
    let Some((options, expected_identity)) = existing_database_read_options(database)? else {
        return Ok(MachineEnrollmentMetadataRow::DatabaseAbsent);
    };
    read_enrollment_snapshot(database, &options, expected_identity).await
}

/// Reads enrollment metadata from `<directory>/credentials.sqlite` without creating
/// files, falling back read-only to a pre-upgrade sibling `machine_local.sqlite`
/// when `credentials.sqlite` does not yet exist or does not yet contain a
/// `machine_identity` row.
pub async fn read_machine_enrollment_row_in_directory(
    directory: &Path,
) -> Result<MachineEnrollmentMetadataRow, EnrollmentMetadataReadError> {
    let credentials = directory.join(CREDENTIALS_DATABASE);
    match read_machine_enrollment_row(&credentials).await? {
        primary @ (MachineEnrollmentMetadataRow::DatabaseAbsent
        | MachineEnrollmentMetadataRow::MachineAbsent) => {
            let legacy = directory.join(LEGACY_MACHINE_LOCAL_DATABASE);
            let Some((options, expected_identity)) = existing_database_read_options(&legacy)?
            else {
                return Ok(primary);
            };
            let mut connection = SqliteConnection::connect_with(&options)
                .await
                .map_err(EnrollmentMetadataQueryError::from)?;
            if let Err(error) = confirm_read_identity(&legacy, expected_identity) {
                let _ = connection.close().await;
                return Err(private_file_error_to_io(error).into());
            }
            let has_table: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'machine_identity' LIMIT 1",
            )
            .fetch_optional(&mut connection)
            .await
            .map_err(EnrollmentMetadataQueryError::from)?;
            let result = if has_table.is_some() {
                let enrollment_cols: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM pragma_table_info('machine_identity')
                     WHERE name IN ('enrollment_generation', 'enrollment_json')",
                )
                .fetch_one(&mut connection)
                .await
                .map_err(EnrollmentMetadataQueryError::from)?;
                match enrollment_cols {
                    2 => fetch_enrollment_metadata(&mut connection, None).await,
                    0 => fetch_pre_enrollment_machine_id(&mut connection).await,
                    _ => Err(EnrollmentRowCorruption::StorageType.into()),
                }
            } else {
                Ok(None)
            };
            let closed = connection.close().await;
            let row = result?;
            closed.map_err(EnrollmentMetadataQueryError::from)?;
            Ok(match row {
                Some((machine_id, enrollment)) => MachineEnrollmentMetadataRow::Found {
                    machine_id,
                    enrollment,
                },
                None => primary,
            })
        }
        other => Ok(other),
    }
}

async fn fetch_pre_enrollment_machine_id(
    connection: &mut SqliteConnection,
) -> Result<Option<(MachineId, StoredEnrollmentRowMetadata)>, EnrollmentMetadataQueryError> {
    let rows: Vec<(Vec<u8>, bool)> = sqlx::query_as(
        "SELECT CAST(machine_id AS BLOB), (typeof(machine_id) = 'text')
         FROM machine_identity LIMIT 2",
    )
    .fetch_all(&mut *connection)
    .await?;
    let mut rows = rows.into_iter();
    let Some((raw_id, valid_storage)) = rows.next() else {
        return Ok(None);
    };
    if rows.next().is_some() {
        return Err(EnrollmentRowCorruption::MultipleMachines.into());
    }
    if !valid_storage {
        return Err(EnrollmentRowCorruption::StorageType.into());
    }
    let machine_id = parse_machine_id(&raw_id)?;
    Ok(Some((machine_id, StoredEnrollmentRowMetadata::Empty)))
}

fn private_file_error_to_io(error: PrivateFileError) -> io::Error {
    match error {
        PrivateFileError::InvalidPath => {
            io::Error::new(io::ErrorKind::InvalidData, "expected a regular file")
        }
        PrivateFileError::Io(source) => source,
    }
}

fn existing_database_read_options(
    database: &Path,
) -> io::Result<Option<(SqliteConnectOptions, FileIdentity)>> {
    let Some(identity) =
        verify_existing_database_for_read(database).map_err(private_file_error_to_io)?
    else {
        return Ok(None);
    };
    Ok(Some((
        SqliteConnectOptions::new()
            .filename(database)
            .create_if_missing(false)
            .read_only(true),
        identity,
    )))
}

async fn read_enrollment_snapshot(
    database: &Path,
    options: &SqliteConnectOptions,
    expected_identity: FileIdentity,
) -> Result<MachineEnrollmentMetadataRow, EnrollmentMetadataReadError> {
    let mut connection = SqliteConnection::connect_with(options)
        .await
        .map_err(EnrollmentMetadataQueryError::from)?;
    if let Err(error) = confirm_read_identity(database, expected_identity) {
        let _ = connection.close().await;
        return Err(private_file_error_to_io(error).into());
    }
    let result = fetch_enrollment_metadata(&mut connection, None).await;
    let closed = connection.close().await;
    let row = result?;
    closed.map_err(EnrollmentMetadataQueryError::from)?;
    Ok(match row {
        Some((machine_id, enrollment)) => MachineEnrollmentMetadataRow::Found {
            machine_id,
            enrollment,
        },
        None => MachineEnrollmentMetadataRow::MachineAbsent,
    })
}

pub(super) async fn fetch_enrollment_metadata(
    connection: &mut SqliteConnection,
    expected_machine_id: Option<&MachineId>,
) -> Result<Option<(MachineId, StoredEnrollmentRowMetadata)>, EnrollmentMetadataQueryError> {
    let rows = sqlx::query!(
        r#"SELECT CAST(machine_id AS BLOB) AS "machine_id!: Vec<u8>",
                  CASE WHEN typeof(enrollment_generation) = 'integer' THEN enrollment_generation END
                      AS "generation?: i64",
                  CAST(enrollment_json AS BLOB) AS "metadata?: Vec<u8>",
                  (typeof(machine_id) = 'text'
                   AND typeof(enrollment_json) IN ('text', 'null')) AS "valid_storage!: bool"
           FROM machine_identity LIMIT 2"#,
    )
    .fetch_all(connection)
    .await?;
    let mut rows = rows.into_iter();
    let Some(row) = rows.next() else {
        return Ok(None);
    };
    if rows.next().is_some() {
        return Err(EnrollmentRowCorruption::MultipleMachines.into());
    }
    if !row.valid_storage {
        return Err(EnrollmentRowCorruption::StorageType.into());
    }
    let machine_id = parse_machine_id(&row.machine_id)?;
    if expected_machine_id.is_some_and(|expected| expected != &machine_id) {
        return Err(EnrollmentRowCorruption::WrongMachine.into());
    }
    let generation = row.generation.ok_or(EnrollmentRowCorruption::StorageType)?;
    let enrollment =
        StoredEnrollmentRowMetadata::from_columns(generation, row.metadata.as_deref())?;
    Ok(Some((machine_id, enrollment)))
}

pub(super) fn parse_machine_id(stored_id: &[u8]) -> Result<MachineId, EnrollmentRowCorruption> {
    std::str::from_utf8(stored_id)
        .ok()
        .and_then(|value| value.parse().ok())
        .ok_or(EnrollmentRowCorruption::MachineId)
}

#[cfg(test)]
#[path = "enrollment_metadata_read_test.rs"]
mod tests;
