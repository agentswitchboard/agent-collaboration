//! SQLite operations on universal `session_credentials` in `credentials.sqlite`.

use crate::session_credential::CredentialRow;
use sqlite_storage_maintenance::{
    CommitSignal, CommitStageError, SignaledTransaction, TransactionStart,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use sqlx::{FromRow, Row, sqlite::SqliteRow};
use workspace_ids::{CentralSessionId, SessionId};

use crate::{
    CredentialsStore, SessionCredentialStoreError, SessionCredentialWrite, StoredSessionCredential,
    private_file_guard::{confirm_read_identity, verify_existing_database_for_read},
};

#[path = "credential_desired_state.rs"]
mod credential_desired_state;

impl CredentialsStore {
    async fn commit_session_credential(
        transaction: SignaledTransaction<'_, sqlx::Sqlite>,
        commits: &CommitSignal,
    ) -> Result<(), sqlx::Error> {
        match transaction.commit_with_stage().await {
            Ok(()) => Ok(()),
            Err(CommitStageError::BeforeCommit(error)) => Err(error),
            Err(CommitStageError::CommitIssued(error)) => {
                // The outcome is uncertain, so readers check once and cannot wake
                // themselves because none of them writes to this store.
                commits.begin_commit(true).settle(true);
                Err(error)
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_credential_save_for_test(&mut self) {
        self.credential_save_fault = true;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_next_credential_receipt_for_test(&mut self) {
        self.credential_receipt_fault = true;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_credential_reopen_for_test(&mut self) {
        self.credential_reopen_fault
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn credential_reopens_for_test(&self) -> usize {
        self.credential_reopens
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Inserts a newly minted encrypted session credential keyed by `central_session_id`.
    pub async fn save_session_credential(
        &mut self,
        write: &SessionCredentialWrite,
        now_ms: i64,
    ) -> Result<(), SessionCredentialStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.credential_save_fault) {
            return Err(SessionCredentialStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture refused the session credential save before writing".to_owned(),
                ),
            ));
        }
        if now_ms < 0 {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        let central_id = write.central_session_id().as_str();
        let machine_id = write.machine_id().as_str();
        let org_id = write.organization_id();
        let enrollment_id = write.enrollment_id();
        let workspace_id = write.workspace_id().as_str();
        let program = write.agent_program().as_str();
        let service_id = write.endpoint_service_id();
        let endpoint_id = write.endpoint_id();
        let agent_session_id = write.agent_session_id().as_str();
        let secret = write.sealed_secret();
        let attachment_generation = write.attachment_generation();

        let writes = self.binding_writes.clone();
        let (mut transaction, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        let inserted = sqlx::query!(
            "INSERT INTO session_credentials (
                central_session_id, machine_id, organization_id, enrollment_id,
                workspace_id, agent_program, endpoint_service_id, endpoint_id,
                agent_session_id, secret_sealed, attachment_generation, secret_generation,
                created_at, updated_at
             )
             SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?
             WHERE NOT EXISTS (
                SELECT 1 FROM session_credentials
                WHERE central_session_id = ? OR agent_session_id = ?
             )",
            central_id,
            machine_id,
            org_id,
            enrollment_id,
            workspace_id,
            program,
            service_id,
            endpoint_id,
            agent_session_id,
            secret,
            attachment_generation,
            now_ms,
            now_ms,
            central_id,
            agent_session_id,
        )
        .execute(&mut *transaction)
        .await?;
        if inserted.rows_affected() != 1 {
            transaction.rollback().await?;
            return Err(SessionCredentialStoreError::Collision);
        }
        let _ = writes.send(Some(write.agent_session_id().clone()));
        Self::commit_session_credential(transaction, commits).await?;
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.credential_receipt_fault) {
            return Err(SessionCredentialStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture discarded the session credential commit receipt".to_owned(),
                ),
            ));
        }
        Ok(())
    }

    /// Replaces an unconfirmed crash-recovery credential for the exact same session attachment.
    ///
    /// Used when `provider-operations.sqlite` is still in `Launched` after a crash between
    /// committing `credentials.sqlite` and committing the local registration row, so Central's
    /// crash-recovery retry rotates the secret for the same `central_session_id` and attachment.
    pub async fn replace_unconfirmed_recovery_credential(
        &mut self,
        write: &SessionCredentialWrite,
        now_ms: i64,
    ) -> Result<StoredSessionCredential, SessionCredentialStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.credential_save_fault) {
            return Err(SessionCredentialStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture refused the session credential save before writing".to_owned(),
                ),
            ));
        }
        if now_ms < 0 || write.attachment_generation() < 1 {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        let central_id = write.central_session_id().as_str();
        let machine_id = write.machine_id().as_str();
        let org_id = write.organization_id();
        let enrollment_id = write.enrollment_id();
        let workspace_id = write.workspace_id().as_str();
        let program = write.agent_program().as_str();
        let service_id = write.endpoint_service_id();
        let endpoint_id = write.endpoint_id();
        let agent_session_id = write.agent_session_id().as_str();
        let secret = write.sealed_secret();
        let incoming_generation = write.attachment_generation();

        let writes = self.binding_writes.clone();
        let (mut transaction, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        let collision: Option<i64> = sqlx::query_scalar!(
            "SELECT 1 AS found FROM session_credentials
             WHERE agent_session_id = ? AND central_session_id != ?
             LIMIT 1",
            agent_session_id,
            central_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if collision.is_some() {
            transaction.rollback().await?;
            return Err(SessionCredentialStoreError::Collision);
        }

        let existing =
            read_credential_by_central_id(&mut transaction, write.central_session_id()).await?;
        match existing {
            None => {
                sqlx::query!(
                    "INSERT INTO session_credentials (
                        central_session_id, machine_id, organization_id, enrollment_id,
                        workspace_id, agent_program, endpoint_service_id, endpoint_id,
                        agent_session_id, secret_sealed, attachment_generation, secret_generation,
                        created_at, updated_at
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
                    central_id,
                    machine_id,
                    org_id,
                    enrollment_id,
                    workspace_id,
                    program,
                    service_id,
                    endpoint_id,
                    agent_session_id,
                    secret,
                    incoming_generation,
                    now_ms,
                    now_ms,
                )
                .execute(&mut *transaction)
                .await?;
            }
            Some(stored) => {
                if !write.matches_attachment_identity(&stored) {
                    transaction.rollback().await?;
                    return Err(SessionCredentialStoreError::Collision);
                }
                if incoming_generation < stored.attachment_generation {
                    transaction.rollback().await?;
                    return Err(SessionCredentialStoreError::StaleAttachmentGeneration {
                        current: stored.attachment_generation,
                        incoming: incoming_generation,
                    });
                }
                sqlx::query!(
                    "UPDATE session_credentials SET
                        secret_sealed = ?,
                        attachment_generation = ?,
                        secret_generation = secret_generation + 1,
                        updated_at = MAX(updated_at, ?)
                     WHERE central_session_id = ?",
                    secret,
                    incoming_generation,
                    now_ms,
                    central_id,
                )
                .execute(&mut *transaction)
                .await?;
            }
        }

        let stored = read_credential_by_central_id(&mut transaction, write.central_session_id())
            .await?
            .ok_or(SessionCredentialStoreError::NotFound)?;
        let _ = writes.send(Some(write.agent_session_id().clone()));
        Self::commit_session_credential(transaction, commits).await?;
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.credential_receipt_fault) {
            return Err(SessionCredentialStoreError::Database(
                sqlx::Error::Protocol(
                    "fixture discarded the session credential commit receipt".to_owned(),
                ),
            ));
        }
        Ok(stored)
    }

    /// Atomically upserts a Central-authorized session attachment keyed by `central_session_id`.
    ///
    /// - On a fresh target Mac/VM/Keychain (no existing row for `central_session_id`), inserts the
    ///   new binding with Central's committed `attachment_generation` and `secret_generation = 1`.
    /// - On an existing row, requires `write.attachment_generation() > existing.attachment_generation`
    ///   so delayed/out-of-order replies from an earlier attachment cannot overwrite a newer one,
    ///   and increments `secret_generation` on update.
    pub async fn upsert_authorized_session_credential(
        &mut self,
        write: &SessionCredentialWrite,
        now_ms: i64,
    ) -> Result<StoredSessionCredential, SessionCredentialStoreError> {
        if now_ms < 0 || write.attachment_generation() < 1 {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        let central_id = write.central_session_id().as_str();
        let machine_id = write.machine_id().as_str();
        let org_id = write.organization_id();
        let enrollment_id = write.enrollment_id();
        let workspace_id = write.workspace_id().as_str();
        let program = write.agent_program().as_str();
        let service_id = write.endpoint_service_id();
        let endpoint_id = write.endpoint_id();
        let agent_session_id = write.agent_session_id().as_str();
        let secret = write.sealed_secret();
        let incoming_generation = write.attachment_generation();

        let writes = self.binding_writes.clone();
        let (mut transaction, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        let collision: Option<i64> = sqlx::query_scalar!(
            "SELECT 1 AS found FROM session_credentials
             WHERE agent_session_id = ? AND central_session_id != ?
             LIMIT 1",
            agent_session_id,
            central_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;
        if collision.is_some() {
            transaction.rollback().await?;
            return Err(SessionCredentialStoreError::Collision);
        }

        let existing_generation: Option<i64> = sqlx::query_scalar!(
            "SELECT attachment_generation FROM session_credentials WHERE central_session_id = ?",
            central_id,
        )
        .fetch_optional(&mut *transaction)
        .await?;

        if let Some(previous) = sqlx::query_file!("src/queries/session_binding_id.sql", central_id)
            .fetch_optional(&mut *transaction)
            .await?
        {
            let _ = writes.send(previous.agent_session_id.parse().ok());
        }
        match existing_generation {
            None => {
                sqlx::query!(
                    "INSERT INTO session_credentials (
                        central_session_id, machine_id, organization_id, enrollment_id,
                        workspace_id, agent_program, endpoint_service_id, endpoint_id,
                        agent_session_id, secret_sealed, attachment_generation, secret_generation,
                        created_at, updated_at
                     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
                    central_id,
                    machine_id,
                    org_id,
                    enrollment_id,
                    workspace_id,
                    program,
                    service_id,
                    endpoint_id,
                    agent_session_id,
                    secret,
                    incoming_generation,
                    now_ms,
                    now_ms,
                )
                .execute(&mut *transaction)
                .await?;
            }
            Some(current_generation) if incoming_generation <= current_generation => {
                transaction.rollback().await?;
                return Err(SessionCredentialStoreError::StaleAttachmentGeneration {
                    current: current_generation,
                    incoming: incoming_generation,
                });
            }
            Some(_) => {
                sqlx::query!(
                    "UPDATE session_credentials SET
                        machine_id = ?,
                        organization_id = ?,
                        enrollment_id = ?,
                        workspace_id = ?,
                        agent_program = ?,
                        endpoint_service_id = ?,
                        endpoint_id = ?,
                        agent_session_id = ?,
                        secret_sealed = ?,
                        attachment_generation = ?,
                        secret_generation = secret_generation + 1,
                        updated_at = MAX(updated_at, ?)
                     WHERE central_session_id = ?",
                    machine_id,
                    org_id,
                    enrollment_id,
                    workspace_id,
                    program,
                    service_id,
                    endpoint_id,
                    agent_session_id,
                    secret,
                    incoming_generation,
                    now_ms,
                    central_id,
                )
                .execute(&mut *transaction)
                .await?;
            }
        }
        let _ = writes.send(Some(write.agent_session_id().clone()));

        let stored = read_credential_by_central_id(&mut transaction, write.central_session_id())
            .await?
            .ok_or(SessionCredentialStoreError::NotFound)?;
        Self::commit_session_credential(transaction, commits).await?;
        Ok(stored)
    }

    pub async fn lookup_session_credential_by_central_id(
        &mut self,
        central_session_id: &CentralSessionId,
    ) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
        read_credential_by_central_id(self.connection_mut().await?, central_session_id).await
    }

    pub async fn lookup_session_credential_by_agent_session_id(
        &mut self,
        agent_session_id: &SessionId,
    ) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
        let agent_id = agent_session_id.as_str();
        read_credential(self.connection_mut().await?, BY_AGENT, agent_id).await
    }

    /// Resolves an uncertain commit through a fresh read-only SQLite connection.
    pub async fn reopen_session_credential_by_central_id(
        &self,
        central_session_id: &CentralSessionId,
    ) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        {
            use std::sync::atomic::Ordering;

            self.credential_reopens.fetch_add(1, Ordering::Relaxed);
            if self.credential_reopen_fault.swap(false, Ordering::Relaxed) {
                return Err(SessionCredentialStoreError::Database(
                    sqlx::Error::Protocol(
                        "fixture could not reopen the session credential row".to_owned(),
                    ),
                ));
            }
        }
        let Some(expected_identity) = verify_existing_database_for_read(&self.database_path)
            .map_err(|_| {
                SessionCredentialStoreError::Database(sqlx::Error::Protocol(
                    "credentials database path failed private-file validation on reopen".to_owned(),
                ))
            })?
        else {
            return Ok(None);
        };
        let options = SqliteConnectOptions::new()
            .filename(&self.database_path)
            .read_only(true);
        let mut reopened = SqliteConnection::connect_with(&options).await?;
        if confirm_read_identity(&self.database_path, expected_identity).is_err() {
            let _ = reopened.close().await;
            return Err(SessionCredentialStoreError::Database(
                sqlx::Error::Protocol(
                    "credentials database path changed while reopening read-only connection"
                        .to_owned(),
                ),
            ));
        }
        let result = read_credential_by_central_id(&mut reopened, central_session_id).await;
        reopened.close().await?;
        result
    }

    pub async fn list_session_credentials(
        &mut self,
    ) -> Result<Vec<StoredSessionCredential>, SessionCredentialStoreError> {
        Ok(readable_credentials(self.session_credential_rows().await?))
    }

    /// Restoring bearer protection requires an inventory of every stored session.
    /// A partial display list cannot establish that every session was protected.
    pub async fn complete_session_credentials(
        &mut self,
    ) -> Result<Vec<StoredSessionCredential>, SessionCredentialStoreError> {
        let rows = self.session_credential_rows().await?;
        let expected = rows.len();
        let credentials = readable_credentials(rows);
        if credentials.len() != expected {
            return Err(SessionCredentialStoreError::InvalidRecord);
        }
        Ok(credentials)
    }

    async fn session_credential_rows(
        &mut self,
    ) -> Result<Vec<SqliteRow>, SessionCredentialStoreError> {
        Ok(sqlx::query(LIST_CREDENTIALS)
            .fetch_all(self.connection_mut().await?)
            .await?)
    }

    pub async fn delete_session_credential(
        &mut self,
        central_session_id: &CentralSessionId,
    ) -> Result<bool, SessionCredentialStoreError> {
        let central_id = central_session_id.as_str();
        let writes = self.binding_writes.clone();
        let (mut transaction, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        if let Some(previous) = sqlx::query_file!("src/queries/session_binding_id.sql", central_id)
            .fetch_optional(&mut *transaction)
            .await?
        {
            let _ = writes.send(previous.agent_session_id.parse().ok());
        }
        let deleted = sqlx::query!(
            "DELETE FROM session_credentials WHERE central_session_id = ?",
            central_id,
        )
        .execute(&mut *transaction)
        .await?;
        Self::commit_session_credential(transaction, commits).await?;
        Ok(deleted.rows_affected() > 0)
    }

    pub async fn delete_session_credential_by_agent_session_id(
        &mut self,
        agent_session_id: &SessionId,
    ) -> Result<bool, SessionCredentialStoreError> {
        let agent_id = agent_session_id.as_str();
        let writes = self.binding_writes.clone();
        let (mut transaction, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        let deleted = sqlx::query!(
            "DELETE FROM session_credentials WHERE agent_session_id = ?",
            agent_id,
        )
        .execute(&mut *transaction)
        .await?;
        let _ = writes.send(Some(agent_session_id.clone()));
        Self::commit_session_credential(transaction, commits).await?;
        Ok(deleted.rows_affected() > 0)
    }
}

async fn read_credential_by_central_id(
    connection: &mut SqliteConnection,
    central_session_id: &CentralSessionId,
) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
    read_credential(connection, BY_CENTRAL, central_session_id.as_str()).await
}

macro_rules! credential_select {
    ($clause:literal) => {
        concat!(
            "SELECT central_session_id, machine_id, organization_id, enrollment_id,
                    workspace_id, agent_program, endpoint_service_id, endpoint_id,
                    agent_session_id, secret_sealed, typeof(secret_sealed) AS secret_class,
                    attachment_generation, secret_generation, created_at, updated_at,
                    desired_state, closed_at_ms
             FROM session_credentials ",
            $clause
        )
    };
}

const LIST_CREDENTIALS: &str = credential_select!("ORDER BY updated_at, central_session_id");
const BY_CENTRAL: &str = credential_select!("WHERE central_session_id = ?");
const BY_AGENT: &str = credential_select!("WHERE agent_session_id = ?");

async fn read_credential(
    connection: &mut SqliteConnection,
    statement: &'static str,
    id: &str,
) -> Result<Option<StoredSessionCredential>, SessionCredentialStoreError> {
    sqlx::query(statement)
        .bind(id)
        .fetch_optional(connection)
        .await?
        .as_ref()
        .map(decode_credential)
        .transpose()
}

fn decode_credential(
    row: &SqliteRow,
) -> Result<StoredSessionCredential, SessionCredentialStoreError> {
    // SQLx also accepts TEXT for Vec<u8>. Sealed credentials must be stored as BLOBs.
    if row.try_get::<&str, _>("secret_class")? != "blob" {
        return Err(SessionCredentialStoreError::InvalidRecord);
    }
    CredentialRow::from_row(row)
        .map_err(|_| SessionCredentialStoreError::InvalidRecord)?
        .decode()
}

fn readable_credentials(rows: Vec<SqliteRow>) -> Vec<StoredSessionCredential> {
    rows.iter()
        .filter_map(|row| {
            decode_credential(row)
                .inspect_err(|_| {
                    tracing::warn!(
                        table = "session_credentials",
                        row_id = "unreadable",
                        reason = "invalid_credential"
                    )
                })
                .ok()
        })
        .collect()
}

#[cfg(test)]
#[path = "session_credential_commit_test.rs"]
mod commit_tests;
