//! Metadata-only persistence for Host-owned external provider operations.
//!
//! This store intentionally has no request, prompt, reply, diagnostic, or transcript input.

use crate::account_profile_pin::{self, Address as PinAddress};
use crate::{ProviderOperationStoreError, provider_operation_record::ProviderOperationRecord};
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState, SessionRef,
};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{
    Connection, Row, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use sqlite_storage_maintenance::{
    CommitSignal, SignaledTransaction, TransactionStart, configure_new_database_options,
    incremental_vacuum_step, prepare_existing_database, sqlite_total_changes,
};

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
const RETENTION_BATCH_LIMIT: i64 = 1_000;

#[path = "provider_retention_cutoff.rs"]
mod cutoff;
use cutoff::first_retention_ms;
pub use cutoff::{PROVIDER_OPERATION_RETENTION_MONTHS, provider_operation_retention_cutoff_ms};
const EXPECTED_COLUMNS: [&str; 15] = [
    "operation_id",
    "operation_kind",
    "binding_json",
    "target_service_id",
    "target_endpoint_id",
    "target_session_id",
    "stage",
    "effect",
    "reconciliation_state",
    "admitted_at_ms",
    "dispatched_at_ms",
    "terminal_at_ms",
    "updated_at_ms",
    "terminal_stop_reason",
    "antigravity_account_id",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderOperationAdmission {
    pub operation_id: OperationId,
    pub operation_kind: ProviderOperationKind,
    pub binding: ConversationBindingIdentity,
    pub admitted_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderOperationAdmissionResult {
    Admitted(ProviderOperationRecord),
    Existing(ProviderOperationRecord),
}

#[path = "provider_uncertain_operations.rs"]
mod uncertain_operations;
pub use uncertain_operations::{StoredUncertainOperation, StoredUncertainOperationsScan};

pub struct ProviderOperationStore {
    pub(crate) connection: SqliteConnection,
    pub(crate) database_path: PathBuf,
    commits: CommitSignal,
    pub(crate) read_scope_changes: std::sync::Arc<tokio::sync::watch::Sender<u64>>,
    pub(crate) registration_read_scope:
        Option<crate::provider_session_registration::RegistrationReadScope>,
    /// Test support (StoreFault, design note §11.8): the next terminal write
    /// of this operation fails without touching its row.
    #[cfg(any(test, feature = "test-support"))]
    terminal_write_fault: Option<OperationId>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) registration_receipt_fault: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) registration_save_fault: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) registration_reopen_fault: std::sync::atomic::AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) registration_reopens: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    dispatch_mark_fault: Option<OperationId>,
    #[cfg(any(test, feature = "test-support"))]
    dispatch_mark_receipt_fault: Option<OperationId>,
}

/// Runs one write statement as a one-statement transaction through
/// [`ProviderOperationStore::transaction`], so it signals like every other write.
pub(crate) trait OneStatementWrite {
    async fn execute_as_transaction(
        self,
        store: &mut ProviderOperationStore,
    ) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>;
}

impl<'q, TArguments> OneStatementWrite for sqlx::query::Query<'q, sqlx::Sqlite, TArguments>
where
    TArguments: sqlx::IntoArguments<sqlx::Sqlite> + 'q,
{
    async fn execute_as_transaction(
        self,
        store: &mut ProviderOperationStore,
    ) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> {
        let mut transaction = store.transaction(TransactionStart::Immediate).await?;
        let result = self.execute(&mut *transaction).await?;
        transaction.commit().await?;
        Ok(result)
    }
}

struct StoredProviderOperationRow {
    antigravity_account_id: Option<String>,
    operation_id: String,
    operation_kind: String,
    binding_json: String,
    target_service_id: Option<String>,
    target_endpoint_id: Option<String>,
    target_session_id: Option<String>,
    stage: String,
    effect: String,
    reconciliation_state: String,
    admitted_at_ms: i64,
    dispatched_at_ms: Option<i64>,
    terminal_at_ms: Option<i64>,
    terminal_stop_reason: Option<String>,
    updated_at_ms: i64,
}

impl ProviderOperationStore {
    pub async fn open(path: &Path) -> Result<Self, ProviderOperationStoreError> {
        let options = configure_new_database_options(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .foreign_keys(true)
                .journal_mode(SqliteJournalMode::Wal)
                .synchronous(SqliteSynchronous::Full)
                .busy_timeout(Duration::from_secs(1)),
            path,
        )?;
        let mut connection = SqliteConnection::connect_with(&options).await?;
        prepare_existing_database(&mut connection, path).await?;
        let had_legacy_secret_column = sqlx::query_scalar::<_, i64>(
            "SELECT 1 FROM pragma_table_info('provider_session_records')
             WHERE name = 'central_secret_sealed'
             LIMIT 1",
        )
        .fetch_optional(&mut connection)
        .await?
        .is_some();
        let scrub_pending_before: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut connection)
            .await?;
        if had_legacy_secret_column {
            sqlx::query("PRAGMA secure_delete = ON")
                .execute(&mut connection)
                .await?;
            switchboard_credentials_store::rescue_legacy_provider_secrets_from_path(path).await?;
        }
        let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await?;
        MIGRATOR.run_direct(None, &mut *transaction, false).await?;
        if had_legacy_secret_column {
            sqlx::query("PRAGMA user_version = 1")
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await?;
        if had_legacy_secret_column || scrub_pending_before == 1 {
            scrub_dropped_credential_pages(&mut connection).await?;
        }
        validate_schema(&mut connection).await?;
        Ok(Self {
            connection,
            database_path: path.to_owned(),
            commits: CommitSignal::new(),
            read_scope_changes: std::sync::Arc::new(tokio::sync::watch::channel(0).0),
            registration_read_scope: None,
            #[cfg(any(test, feature = "test-support"))]
            terminal_write_fault: None,
            #[cfg(any(test, feature = "test-support"))]
            registration_receipt_fault: false,
            #[cfg(any(test, feature = "test-support"))]
            registration_save_fault: false,
            #[cfg(any(test, feature = "test-support"))]
            registration_reopen_fault: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            registration_reopens: Default::default(),
            #[cfg(any(test, feature = "test-support"))]
            dispatch_mark_fault: None,
            #[cfg(any(test, feature = "test-support"))]
            dispatch_mark_receipt_fault: None,
        })
    }

    /// The one transaction function: every write goes through it and signals
    /// [`Self::subscribe_commits`] only after a commit that changed rows.
    pub(crate) async fn transaction(
        &mut self,
        start: TransactionStart,
    ) -> Result<SignaledTransaction<'_, sqlx::Sqlite>, sqlx::Error> {
        let transaction = self.connection.begin_with(start.statement()).await?;
        SignaledTransaction::counting(transaction, sqlite_total_changes, &self.commits).await
    }

    /// A receiver that wakes after each committed transaction that changed rows.
    #[must_use]
    pub fn subscribe_commits(&self) -> tokio::sync::watch::Receiver<u64> {
        self.commits.subscribe()
    }

    /// Releases one bounded batch of free pages after provider-operation retention.
    pub async fn incremental_vacuum_step(&mut self) -> Result<(), ProviderOperationStoreError> {
        incremental_vacuum_step(&mut self.connection).await?;
        Ok(())
    }

    pub async fn close(self) -> Result<(), ProviderOperationStoreError> {
        self.connection.close().await?;
        Ok(())
    }

    pub async fn admit(
        &mut self,
        admission: ProviderOperationAdmission,
    ) -> Result<ProviderOperationAdmissionResult, ProviderOperationStoreError> {
        self.admit_with_target(admission, None, None, None, || true)
            .await?
            .ok_or(ProviderOperationStoreError::TransitionConflict)
    }

    /// A queued prompt first acquires a durable row when its dispatch mark
    /// is written. The target and mark take effect in the same statement.
    pub async fn admit_queued_prompt_at_dispatch(
        &mut self,
        admission: ProviderOperationAdmission,
        target: &SessionRef,
        dispatched_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        if admission.operation_kind != ProviderOperationKind::ConversationPrompt {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        match self
            .admit_with_target(
                admission,
                Some(target),
                Some(dispatched_at_ms),
                None,
                || true,
            )
            .await?
        {
            Some(ProviderOperationAdmissionResult::Admitted(record)) => Ok(record),
            _ => Err(ProviderOperationStoreError::TransitionConflict),
        }
    }

    /// Records Host admission, its target and its optional dispatch mark as one
    /// transaction. `None` means the admission guard revoked it before COMMIT.
    pub async fn admit_with_target(
        &mut self,
        admission: ProviderOperationAdmission,
        target: Option<&SessionRef>,
        dispatched_at_ms: Option<i64>,
        antigravity_account_id: Option<uuid::Uuid>,
        may_commit: impl FnOnce() -> bool + Send,
    ) -> Result<Option<ProviderOperationAdmissionResult>, ProviderOperationStoreError> {
        validate_create_pin(
            &admission.binding,
            admission.operation_kind,
            antigravity_account_id,
        )?;
        let dispatched_at_ms = dispatched_at_ms.map(|stamp| stamp.max(admission.admitted_at_ms));
        let (stage, effect) = if dispatched_at_ms.is_some() {
            (
                ProviderOperationStage::MayHaveDispatched,
                ProviderOperationEffect::Unknown,
            )
        } else {
            (
                ProviderOperationStage::Admitted,
                ProviderOperationEffect::None,
            )
        };
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        let result = sqlx::query!(
            "INSERT OR IGNORE INTO provider_operations (
                operation_id,operation_kind,binding_json,
                target_service_id,target_endpoint_id,target_session_id,
                stage,effect,reconciliation_state,admitted_at_ms,dispatched_at_ms,updated_at_ms,antigravity_account_id
             ) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
            admission.operation_id.as_str(),
            encode_enum(admission.operation_kind)?,
            encode_closed(&admission.binding)?,
            target.map(|target| String::from(target.endpoint.service_id.clone())),
            target.map(|target| String::from(target.endpoint.endpoint_id.clone())),
            target.map(|target| String::from(target.session_id.clone())),
            encode_enum(stage)?,
            encode_enum(effect)?,
            encode_enum(ProviderReconciliationState::Unresolved)?,
            admission.admitted_at_ms,
            dispatched_at_ms,
            dispatched_at_ms.unwrap_or(admission.admitted_at_ms),
            antigravity_account_id.map(|id|id.to_string()),
        )
        .execute(&mut *transaction)
        .await?;
        let record = Self::read_operation(&mut transaction, &admission.operation_id)
            .await?
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
        if !transaction.commit_if(may_commit).await? {
            return Ok(None);
        }
        Ok(Some(if result.rows_affected() == 1 {
            ProviderOperationAdmissionResult::Admitted(record)
        } else {
            ProviderOperationAdmissionResult::Existing(record)
        }))
    }

    pub async fn inspect(
        &mut self,
        operation_id: &OperationId,
    ) -> Result<Option<ProviderOperationRecord>, ProviderOperationStoreError> {
        Self::read_operation(&mut self.connection, operation_id).await
    }

    async fn read_operation(
        connection: &mut SqliteConnection,
        operation_id: &OperationId,
    ) -> Result<Option<ProviderOperationRecord>, ProviderOperationStoreError> {
        sqlx::query_as!(
            StoredProviderOperationRow,
            "SELECT operation_id,operation_kind,binding_json,
                    target_service_id,target_endpoint_id,target_session_id,
                    stage,effect,reconciliation_state,admitted_at_ms,dispatched_at_ms,
                    terminal_at_ms,terminal_stop_reason,updated_at_ms,antigravity_account_id
             FROM provider_operations WHERE operation_id=?",
            operation_id.as_str(),
        )
        .fetch_optional(connection)
        .await?
        .map(decode_record)
        .transpose()
    }

    #[cfg(feature = "test-support")]
    pub fn pause_next_admission_after_commit_for_test(
        &self,
    ) -> sqlite_storage_maintenance::CommitPause {
        self.commits
            .pause_next_commit_at(sqlite_storage_maintenance::CommitPoint::AfterCommitReturned)
    }

    #[cfg(feature = "test-support")]
    pub fn pause_next_write_before_commit_for_test(
        &self,
    ) -> sqlite_storage_maintenance::CommitPause {
        self.commits
            .pause_next_commit_at(sqlite_storage_maintenance::CommitPoint::BeforeCommitInvoked)
    }

    /// Unacknowledged unknown operations for this binding, excluding completed
    /// restore attempts whose local owner is already retired.
    pub async fn unknown_operations(
        &mut self,
        binding: &ProviderBindingIdentity,
    ) -> Result<Vec<(OperationId, Option<SessionRef>)>, ProviderOperationStoreError> {
        Ok(self
            .stored_uncertain_operations(binding)
            .await?
            .into_iter()
            .filter(|row| row.stage != ProviderOperationStage::Terminal || !row.kind.is_restore())
            .map(|row| (row.operation, row.target))
            .collect())
    }

    pub async fn blocking_uncertain_operation_ids(
        &mut self,
        binding: &ProviderBindingIdentity,
        target: Option<&SessionRef>,
    ) -> Result<Vec<OperationId>, ProviderOperationStoreError> {
        Ok(self
            .unknown_operations(binding)
            .await?
            .into_iter()
            .filter(|(_, held_target)| held_target.is_none() || held_target.as_ref() == target)
            .map(|(operation, _)| operation)
            .collect())
    }
}

impl ProviderOperationStore {
    pub async fn account_profile_pin(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<uuid::Uuid>, ProviderOperationStoreError> {
        account_profile_pin::read_pin(&mut self.connection, PinAddress::Provider(target)).await
    }

    pub async fn account_profile_pin_by_central_session(
        &mut self,
        central_session_id: uuid::Uuid,
    ) -> Result<Option<uuid::Uuid>, ProviderOperationStoreError> {
        account_profile_pin::read_pin(
            &mut self.connection,
            PinAddress::Central(central_session_id),
        )
        .await
    }

    pub async fn pin_account_profile_if_absent(
        &mut self,
        target: &SessionRef,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        self.pin_once(PinAddress::Provider(target), profile_id)
            .await
    }

    pub async fn pin_account_profile_by_central_session_if_absent(
        &mut self,
        central_session_id: uuid::Uuid,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        self.pin_once(PinAddress::Central(central_session_id), profile_id)
            .await
    }

    async fn pin_once(
        &mut self,
        address: PinAddress<'_>,
        profile_id: uuid::Uuid,
    ) -> Result<uuid::Uuid, ProviderOperationStoreError> {
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        let winner = account_profile_pin::pin_once(&mut transaction, address, profile_id).await?;
        transaction.commit().await?;
        Ok(winner)
    }
}

#[path = "provider_operation_transitions.rs"]
mod transitions;

fn validate_create_pin(
    binding: &ConversationBindingIdentity,
    kind: ProviderOperationKind,
    pin: Option<uuid::Uuid>,
) -> Result<(), ProviderOperationStoreError> {
    let required = kind == ProviderOperationKind::ConversationCreate
        && matches!(binding, ConversationBindingIdentity::ExternalProvider{binding} if binding.runtime.provider==collaboration_protocol::ProviderKind::Antigravity);
    if required != pin.is_some()
        || pin.is_some_and(|id| !crate::provider_operation_record::valid_pin(id))
    {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    Ok(())
}

fn decode_record(
    row: StoredProviderOperationRow,
) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
    let target_parts = (
        row.target_service_id,
        row.target_endpoint_id,
        row.target_session_id,
    );
    let target = match target_parts {
        (None, None, None) => None,
        (Some(service_id), Some(endpoint_id), Some(session_id)) => Some(SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: collaboration_protocol::UuidIdentity::try_from(service_id)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
                endpoint_id: collaboration_protocol::EndpointId::try_from(endpoint_id)
                    .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
            },
            session_id: collaboration_protocol::SessionId::try_from(session_id)
                .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        }),
        _ => return Err(ProviderOperationStoreError::InvalidRecord),
    };
    let record = ProviderOperationRecord {
        antigravity_account_id: crate::provider_operation_record::decode_pin(
            row.antigravity_account_id,
        )?,
        operation_id: OperationId::try_from(row.operation_id)
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?,
        operation_kind: decode_enum(row.operation_kind)?,
        binding: decode_binding(&row.binding_json)?,
        target,
        stage: decode_enum(row.stage)?,
        effect: decode_enum(row.effect)?,
        reconciliation_state: decode_enum(row.reconciliation_state)?,
        admitted_at_ms: row.admitted_at_ms,
        dispatched_at_ms: row.dispatched_at_ms,
        terminal_at_ms: row.terminal_at_ms,
        terminal_stop_reason: row.terminal_stop_reason.map(decode_enum).transpose()?,
        updated_at_ms: row.updated_at_ms,
    };
    validate_record(&record)?;
    Ok(record)
}

pub(crate) fn encode_enum<T: Serialize>(value: T) -> Result<String, ProviderOperationStoreError> {
    let value =
        serde_json::to_value(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
    value
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or(ProviderOperationStoreError::InvalidRecord)
}

async fn scrub_dropped_credential_pages(
    connection: &mut SqliteConnection,
) -> Result<(), sqlx::Error> {
    verify_wal_checkpoint_truncate(connection).await?;
    sqlx::query("VACUUM").execute(&mut *connection).await?;
    verify_wal_checkpoint_truncate(connection).await?;
    sqlx::query("PRAGMA user_version = 0")
        .execute(&mut *connection)
        .await?;
    Ok(())
}

async fn verify_wal_checkpoint_truncate(
    connection: &mut SqliteConnection,
) -> Result<(), sqlx::Error> {
    let (busy, log, checkpointed): (i64, i64, i64) =
        sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_one(&mut *connection)
            .await?;
    if busy != 0 || log != checkpointed {
        return Err(sqlx::Error::Protocol(format!(
            "legacy credential WAL checkpoint did not complete (busy={busy}, log={log}, checkpointed={checkpointed})"
        )));
    }
    Ok(())
}

fn decode_enum<T: DeserializeOwned>(value: String) -> Result<T, ProviderOperationStoreError> {
    serde_json::from_value(serde_json::Value::String(value))
        .map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn encode_closed<T: Serialize>(value: &T) -> Result<String, ProviderOperationStoreError> {
    serde_json::to_string(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn decode_closed<T: DeserializeOwned>(value: &str) -> Result<T, ProviderOperationStoreError> {
    serde_json::from_str(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)
}

fn decode_binding(value: &str) -> Result<ConversationBindingIdentity, ProviderOperationStoreError> {
    if let Ok(binding) = decode_closed(value) {
        return Ok(binding);
    }
    let legacy: ProviderBindingIdentity = decode_closed(value)?;
    Ok(ConversationBindingIdentity::ExternalProvider { binding: legacy })
}

fn validate_record(record: &ProviderOperationRecord) -> Result<(), ProviderOperationStoreError> {
    validate_create_pin(
        &record.binding,
        record.operation_kind,
        record.antigravity_account_id,
    )?;
    let timestamps_valid = record.updated_at_ms >= record.admitted_at_ms
        && record
            .dispatched_at_ms
            .is_none_or(|value| value >= record.admitted_at_ms && value <= record.updated_at_ms)
        && record
            .terminal_at_ms
            .is_none_or(|value| value >= record.admitted_at_ms && value <= record.updated_at_ms);
    let state_valid = match record.stage {
        ProviderOperationStage::Admitted => {
            record.effect == ProviderOperationEffect::None
                && record.dispatched_at_ms.is_none()
                && record.terminal_at_ms.is_none()
        }
        ProviderOperationStage::MayHaveDispatched => {
            record.effect == ProviderOperationEffect::Unknown
                && record.dispatched_at_ms.is_some()
                && record.terminal_at_ms.is_none()
        }
        ProviderOperationStage::Terminal => record.terminal_at_ms.is_some(),
    };
    let outcome_valid = record.terminal_stop_reason.as_ref().is_none_or(|_| {
        record.operation_kind == ProviderOperationKind::ConversationPrompt
            && record.stage == ProviderOperationStage::Terminal
            && record.effect == ProviderOperationEffect::Applied
    });
    if timestamps_valid && state_valid && outcome_valid {
        Ok(())
    } else {
        Err(ProviderOperationStoreError::InvalidRecord)
    }
}

async fn validate_schema(
    connection: &mut SqliteConnection,
) -> Result<(), ProviderOperationStoreError> {
    // SQLite PRAGMA metadata has no stable SQLx compile-time column mapping;
    // every state-changing and state-reading provider query is checked above.
    let columns = sqlx::query("PRAGMA table_info(provider_operations)")
        .fetch_all(connection)
        .await?
        .into_iter()
        .map(|row| row.try_get::<String, _>("name"))
        .collect::<Result<Vec<_>, _>>()?;
    if columns.iter().map(String::as_str).eq(EXPECTED_COLUMNS) {
        Ok(())
    } else {
        Err(ProviderOperationStoreError::InvalidRecord)
    }
}

#[cfg(any(test, feature = "test-support"))]
impl ProviderOperationStore {
    /// StoreFault (design note §11.8): the next terminal write of
    /// `operation_id` fails and leaves its row as it was.
    pub fn fail_next_terminal_write_of(&mut self, operation_id: &OperationId) {
        self.terminal_write_fault = Some(operation_id.clone());
    }

    /// Fail the next dispatch mark of this operation before its transaction.
    pub fn fail_next_dispatch_mark_of(&mut self, operation_id: &OperationId) {
        self.dispatch_mark_fault = Some(operation_id.clone());
    }

    /// Fail the receipt after the next dispatch mark of this operation commits.
    pub fn fail_next_dispatch_mark_receipt_of(&mut self, operation_id: &OperationId) {
        self.dispatch_mark_receipt_fault = Some(operation_id.clone());
    }
}

#[cfg(test)]
#[path = "provider_operation_store_test.rs"]
mod tests;
