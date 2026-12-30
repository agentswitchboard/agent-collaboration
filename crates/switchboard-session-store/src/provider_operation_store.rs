//! Metadata-only persistence for Host-owned external provider operations.
//!
//! This store intentionally has no request, prompt, reply, diagnostic, or transcript input.

use crate::ProviderOperationStoreError;
use crate::account_profile_pin::{self, Address as PinAddress};
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState, SessionRef,
};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::{Connection, SqliteConnection};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use switchboard_session_store_contracts::{
    ProviderOperationAdmission, ProviderOperationAdmissionResult, ProviderOperationRecord,
    decode_pin, valid_pin,
};

use sqlite_storage_maintenance::{
    CommitSignal, SignaledTransaction, TransactionStart, incremental_vacuum_step,
    sqlite_total_changes,
};

const RETENTION_BATCH_LIMIT: i64 = 1_000;

#[path = "provider_retention_cutoff.rs"]
mod cutoff;
use cutoff::first_retention_ms;
pub use cutoff::{PROVIDER_OPERATION_RETENTION_MONTHS, provider_operation_retention_cutoff_ms};
#[path = "provider_store_schema.rs"]
mod schema;

#[path = "provider_uncertain_operations.rs"]
mod uncertain_operations;

pub struct ProviderOperationStore {
    connection: Option<SqliteConnection>,
    reconnect_options: sqlx::sqlite::SqliteConnectOptions,

    #[cfg(any(test, feature = "test-support"))]
    page_limit: Option<u32>,
    pub(crate) side_follows: crate::side_session_records::SideFollows,
    pub(crate) database_path: PathBuf,
    commits: CommitSignal,
    pub(crate) binding_writes: tokio::sync::broadcast::Sender<Option<workspace_ids::SessionId>>,
    pub(crate) reported_unreadable_registrations: std::collections::BTreeSet<String>,
    /// The due read and the prune pass the same unreadable rows; they are logged once.
    reported_invalid_retention_ids: bool,
    session_row_writes: Arc<AtomicU64>,
    #[cfg(feature = "test-support")]
    refuse_next_statement: bool,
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
        #[cfg(feature = "test-support")]
        let refuse = std::mem::take(&mut store.refuse_next_statement);
        let mut transaction = store.transaction(TransactionStart::Immediate).await?;
        let result = self.execute(&mut *transaction).await?;
        #[cfg(feature = "test-support")]
        if refuse {
            transaction.commit_if(|| false).await?;
            return Err(sqlx::Error::Protocol("fixture refused commit".to_owned()));
        }
        transaction.commit().await?;
        Ok(result)
    }
}

#[path = "provider_operation_row.rs"]
mod operation_row;
use operation_row::{StoredProviderOperationRow, decode_operation_target, decode_record};
#[path = "remote_prompt_proof.rs"]
mod remote_prompt_proof;
impl ProviderOperationStore {
    async fn install_session_hook(
        connection: &mut SqliteConnection,
        session_row_writes: &Arc<AtomicU64>,
    ) -> Result<(), sqlx::Error> {
        let writes = Arc::clone(session_row_writes);
        connection
            .lock_handle()
            .await?
            .set_update_hook(move |update| {
                if update.table == "provider_session_records" {
                    writes.fetch_add(1, Ordering::Relaxed);
                }
            });
        Ok(())
    }

    pub async fn open(path: &Path) -> Result<Self, ProviderOperationStoreError> {
        let (mut connection, options) = schema::open_migrated_connection(path).await?;

        // Only a filter for commit notifications. Rolled-back writes can cost one
        // extra read. Every new session writer connection must hook this same counter.
        // The hook matches one table by name, so update it if that table is
        // renamed or the list starts reading another table in this store.
        let session_row_writes = Arc::new(AtomicU64::new(0));
        Self::install_session_hook(&mut connection, &session_row_writes).await?;

        Ok(Self {
            connection: Some(connection),
            reconnect_options: options.create_if_missing(false),

            #[cfg(any(test, feature = "test-support"))]
            page_limit: None,
            side_follows: Default::default(),
            database_path: path.to_owned(),
            commits: CommitSignal::new(),
            binding_writes: tokio::sync::broadcast::channel(256).0,
            reported_invalid_retention_ids: false,
            session_row_writes,
            #[cfg(feature = "test-support")]
            refuse_next_statement: false,
            read_scope_changes: std::sync::Arc::new(tokio::sync::watch::channel(0).0),
            registration_read_scope: None,
            reported_unreadable_registrations: Default::default(),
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
        self.ensure_connection().await?;
        let transaction = self
            .connection
            .as_mut()
            .ok_or(sqlx::Error::PoolClosed)?
            .begin_with(start.statement())
            .await?;
        SignaledTransaction::counting(transaction, sqlite_total_changes, &self.commits).await
    }

    async fn ensure_connection(&mut self) -> Result<(), sqlx::Error> {
        if let Some(connection) = self.connection.as_mut() {
            if !sqlite_storage_maintenance::is_connection_stuck_in_transaction(connection).await? {
                return Ok(());
            }
            if let Some(stale) = self.connection.take() {
                stale.close().await?;
            }
        }

        let mut connection = SqliteConnection::connect_with(&self.reconnect_options).await?;

        Self::install_session_hook(&mut connection, &self.session_row_writes).await?;
        #[cfg(any(test, feature = "test-support"))]
        let connection = {
            let mut connection = connection;
            if let Some(limit) = self.page_limit {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "PRAGMA max_page_count = {limit}"
                )))
                .execute(&mut connection)
                .await?;
            }
            connection
        };
        self.connection = Some(connection);
        Ok(())
    }

    pub(crate) async fn connection_mut(&mut self) -> Result<&mut SqliteConnection, sqlx::Error> {
        self.ensure_connection().await?;
        self.connection.as_mut().ok_or(sqlx::Error::PoolClosed)
    }

    /// A receiver that wakes after each committed transaction that changed rows.
    #[must_use]
    pub fn subscribe_commits(&self) -> tokio::sync::watch::Receiver<u64> {
        self.commits.subscribe()
    }

    #[must_use]
    pub fn session_row_writes(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.session_row_writes)
    }

    /// Hints are consumed only after the commit signal, under the store lock.
    /// A rollback can add a redundant lookup, never an uncommitted binding.
    pub fn subscribe_binding_writes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<Option<workspace_ids::SessionId>> {
        self.binding_writes.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn binding_cost_connection(&mut self) -> &mut sqlx::SqliteConnection {
        &mut self.connection
    }

    pub(crate) fn note_binding_write(&self, id: &str) {
        let _ = self.binding_writes.send(id.parse().ok());
    }

    #[cfg(feature = "test-support")]
    pub fn refuse_next_statement_commit_for_test(&mut self) {
        self.refuse_next_statement = true;
    }

    /// Releases one bounded batch of free pages after provider-operation retention.
    pub async fn incremental_vacuum_step(&mut self) -> Result<(), ProviderOperationStoreError> {
        incremental_vacuum_step(self.connection_mut().await?).await?;
        Ok(())
    }

    pub async fn close(self) -> Result<(), ProviderOperationStoreError> {
        if let Some(connection) = self.connection {
            connection.close().await?;
        }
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
        validate_saved_binding(&admission.binding, admission.operation_kind, target)?;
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
        Self::read_operation(self.connection_mut().await?, operation_id).await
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
                    terminal_at_ms,terminal_stop_reason,updated_at_ms,antigravity_account_id,caller_central_session_id,turn_id,history_id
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
            .filter(|row| {
                row.unreadable
                    || row.stage != ProviderOperationStage::Terminal
                    || !row.kind.is_restore()
            })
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
        account_profile_pin::read_pin(self.connection_mut().await?, PinAddress::Provider(target))
            .await
    }

    pub async fn account_profile_pin_by_central_session(
        &mut self,
        central_session_id: uuid::Uuid,
    ) -> Result<Option<uuid::Uuid>, ProviderOperationStoreError> {
        account_profile_pin::read_pin(
            self.connection_mut().await?,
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
        match address {
            PinAddress::Provider(target) => {
                self.note_binding_write(&String::from(target.session_id.clone()))
            }
            PinAddress::Central(id) => {
                let central = id.to_string();
                if let Some(session) = sqlx::query_scalar!("SELECT target_session_id FROM provider_session_records WHERE central_session_id = ?", central)
                    .fetch_optional(&mut self.connection).await? {
                    self.note_binding_write(&session);
                }
            }
        }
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
    if required != pin.is_some() || pin.is_some_and(|id| !valid_pin(id)) {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    Ok(())
}

fn validate_saved_binding(
    binding: &ConversationBindingIdentity,
    kind: ProviderOperationKind,
    target: Option<&SessionRef>,
) -> Result<(), ProviderOperationStoreError> {
    if let ConversationBindingIdentity::SavedSession { endpoint } = binding
        && (!matches!(
            kind,
            ProviderOperationKind::ConversationClose | ProviderOperationKind::ConversationReopen
        ) || target.is_none_or(|session| &session.endpoint != endpoint))
    {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    Ok(())
}

pub(crate) fn encode_enum<T: Serialize>(value: T) -> Result<String, ProviderOperationStoreError> {
    let value =
        serde_json::to_value(value).map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
    value
        .as_str()
        .map(ToOwned::to_owned)
        .ok_or(ProviderOperationStoreError::InvalidRecord)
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
    validate_saved_binding(
        &record.binding,
        record.operation_kind,
        record.target.as_ref(),
    )?;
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
    let proof_valid = record.history_id.is_some() == record.turn_id.is_some()
        && record.turn_id.as_ref().is_none_or(|turn| {
            record.caller_central_session_id.is_some()
                && record.stage == ProviderOperationStage::Terminal
                && record.effect == ProviderOperationEffect::Applied
                && !turn.is_empty()
                && turn.len() <= 256
                && !turn.chars().any(char::is_control)
        })
        && (record.caller_central_session_id.is_none()
            || (record.target.is_some()
                && record.operation_kind == ProviderOperationKind::ConversationPrompt));
    if proof_valid && timestamps_valid && state_valid && outcome_valid {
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
