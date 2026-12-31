use super::{
    OneStatementWrite, ProviderOperationRecord, ProviderOperationStore,
    ProviderOperationStoreError, RETENTION_BATCH_LIMIT, StoredProviderOperationRow,
    TransactionStart, decode_record, encode_enum, first_retention_ms,
};
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderOperationEffect, ProviderOperationStage,
    ProviderPromptStopReason, ProviderReconciliationState, SessionRef, UuidIdentity,
};
use sqlx::{Executor, Row};
use std::{collections::HashSet, num::NonZeroU32};

// Both nonterminal stages require a NULL terminal time. Seek in the retention
// index so startup never walks completed history. Look up the next page's
// first key by rowid inside SQLite, even when that key is not valid UTF-8.
const STARTUP_PAGE: u16 = 256;
const STARTUP_OPERATIONS: &str =
    "SELECT rowid, operation_id, operation_kind, binding_json,
            target_service_id, target_endpoint_id, target_session_id,
            stage, effect, reconciliation_state, admitted_at_ms, dispatched_at_ms,
            terminal_at_ms, terminal_stop_reason, updated_at_ms, antigravity_account_id,
            caller_central_session_id, turn_id, history_id
     FROM provider_operations
     WHERE terminal_at_ms IS NULL AND stage != ?
       AND operation_id >= COALESCE((SELECT operation_id FROM provider_operations WHERE rowid = ?), '')
     ORDER BY operation_id LIMIT ?";

fn decode_startup_operation(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
    decode_record(StoredProviderOperationRow {
        operation_id: row.try_get("operation_id")?,
        operation_kind: row.try_get("operation_kind")?,
        binding_json: row.try_get("binding_json")?,
        target_service_id: row.try_get("target_service_id")?,
        target_endpoint_id: row.try_get("target_endpoint_id")?,
        target_session_id: row.try_get("target_session_id")?,
        stage: row.try_get("stage")?,
        effect: row.try_get("effect")?,
        reconciliation_state: row.try_get("reconciliation_state")?,
        admitted_at_ms: row.try_get("admitted_at_ms")?,
        dispatched_at_ms: row.try_get("dispatched_at_ms")?,
        terminal_at_ms: row.try_get("terminal_at_ms")?,
        terminal_stop_reason: row.try_get("terminal_stop_reason")?,
        updated_at_ms: row.try_get("updated_at_ms")?,
        antigravity_account_id: row.try_get("antigravity_account_id")?,
        caller_central_session_id: row.try_get("caller_central_session_id")?,
        turn_id: row.try_get("turn_id")?,
        history_id: row.try_get("history_id")?,
    })
}

impl ProviderOperationStore {
    /// A previous process can no longer own an external provider operation.
    /// Reuse the live custody rules, including recovery of pinned creates.
    pub async fn settle_prior_epoch_operations(
        &mut self,
        current_service_epoch: &UuidIdentity,
        observed_at_ms: i64,
    ) -> Result<u64, ProviderOperationStoreError> {
        let mut settled = 0_u64;
        let mut next_row: Option<i64> = None;
        let terminal = encode_enum(ProviderOperationStage::Terminal)?;
        loop {
            let mut rows = sqlx::query(STARTUP_OPERATIONS)
                .bind(&terminal)
                .bind(next_row)
                .bind(i64::from(STARTUP_PAGE) + 1)
                .fetch_all(self.connection_mut().await?)
                .await?;
            // Leave the extra row untouched until the next page. Settling a
            // row removes it from the index range, so OFFSET would skip work.
            next_row = if rows.len() > usize::from(STARTUP_PAGE) {
                rows.pop().map(|row| row.try_get("rowid")).transpose()?
            } else {
                None
            };
            for row in rows {
                let Ok(record) = decode_startup_operation(&row) else {
                    tracing::warn!(
                        table = "provider_operations",
                        "startup skipped an unreadable operation"
                    );
                    continue;
                };
                let ConversationBindingIdentity::ExternalProvider { binding } = &record.binding
                else {
                    continue;
                };
                if binding.generation.service_epoch == *current_service_epoch {
                    continue;
                }
                let result = self
                    .reconcile_unowned_operation(record, observed_at_ms)
                    .await?;
                if result.stage == ProviderOperationStage::Terminal {
                    settled += 1;
                }
            }
            if next_row.is_none() {
                return Ok(settled);
            }
        }
    }

    pub async fn mark_may_have_dispatched(
        &mut self,
        operation_id: &OperationId,
        dispatched_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        self.mark_may_have_dispatched_if(operation_id, dispatched_at_ms, || true)
            .await?
            .ok_or(ProviderOperationStoreError::TransitionConflict)
    }

    /// Return the dispatch mark only after the guarded transaction commits.
    /// The record is read in the transaction so no fallible read follows COMMIT.
    pub async fn mark_may_have_dispatched_if(
        &mut self,
        operation_id: &OperationId,
        dispatched_at_ms: i64,
        may_commit: impl FnOnce() -> bool + Send,
    ) -> Result<Option<ProviderOperationRecord>, ProviderOperationStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.dispatch_mark_fault.as_ref() == Some(operation_id) {
            self.dispatch_mark_fault = None;
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET stage=?,effect=?,dispatched_at_ms=MAX(admitted_at_ms,?),updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage=?",
             encode_enum(ProviderOperationStage::MayHaveDispatched)?,
             encode_enum(ProviderOperationEffect::Unknown)?, dispatched_at_ms,
             dispatched_at_ms, operation_id.as_str(),
             encode_enum(ProviderOperationStage::Admitted)?,
        )
        .execute(&mut *transaction)
        .await?;
        let record = Self::read_operation(&mut transaction, operation_id)
            .await?
            .ok_or(ProviderOperationStoreError::NotFound)?;
        if result.rows_affected() == 0
            && (record.stage != ProviderOperationStage::MayHaveDispatched
                || record.dispatched_at_ms.is_none())
        {
            return Err(ProviderOperationStoreError::TransitionConflict);
        }
        let committed = transaction.commit_if(may_commit).await?;
        #[cfg(any(test, feature = "test-support"))]
        if committed && self.dispatch_mark_receipt_fault.as_ref() == Some(operation_id) {
            self.dispatch_mark_receipt_fault = None;
            return Err(ProviderOperationStoreError::Database(
                sqlx::Error::Protocol("injected dispatch mark receipt failure".to_owned()),
            ));
        }
        Ok(committed.then_some(record))
    }

    /// Returns a row marked for dispatch to Admitted with no effect when the
    /// send was refused before anything reached the agent: a steer the agent
    /// answered promptRequired, or a prompt the runtime refused because a
    /// turn was running (D1 R12, R14). Never for a send that may have left.
    pub async fn unmark_undispatched(
        &mut self,
        operation_id: &OperationId,
        updated_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET stage=?,effect=?,dispatched_at_ms=NULL,updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage=?",
             encode_enum(ProviderOperationStage::Admitted)?,
             encode_enum(ProviderOperationEffect::None)?, updated_at_ms,
             operation_id.as_str(), encode_enum(ProviderOperationStage::MayHaveDispatched)?,
        )
        .execute_as_transaction(self)
        .await?;
        self.transition_result(operation_id, result.rows_affected(), |record| {
            record.stage == ProviderOperationStage::Admitted
                && record.effect == ProviderOperationEffect::None
                && record.dispatched_at_ms.is_none()
        })
        .await
    }

    pub async fn record_target(
        &mut self,
        operation_id: &OperationId,
        target: &SessionRef,
        observed_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        let target_service_id = String::from(target.endpoint.service_id.clone());
        let target_endpoint_id = String::from(target.endpoint.endpoint_id.clone());
        let target_session_id = String::from(target.session_id.clone());
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET target_service_id=?,target_endpoint_id=?,target_session_id=?,updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND (
                target_session_id IS NULL OR (
                    target_service_id=? AND target_endpoint_id=? AND target_session_id=?
                )
             )",
             target_service_id, target_endpoint_id, target_session_id, observed_at_ms,
             operation_id.as_str(), target_service_id, target_endpoint_id, target_session_id,
        )
        .execute_as_transaction(self)
        .await?;
        self.transition_result(operation_id, result.rows_affected(), |record| {
            record.target.as_ref() == Some(target)
        })
        .await
    }

    pub async fn record_terminal(
        &mut self,
        operation_id: &OperationId,
        effect: ProviderOperationEffect,
        reconciliation_state: ProviderReconciliationState,
        terminal_stop_reason: Option<ProviderPromptStopReason>,
        terminal_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.terminal_write_fault.as_ref() == Some(operation_id) {
            self.terminal_write_fault = None;
            return Err(ProviderOperationStoreError::Database(
                sqlx::Error::Protocol("injected terminal write failure".to_owned()),
            ));
        }
        let encoded_stop_reason = terminal_stop_reason.as_ref().map(encode_enum).transpose()?;
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET stage=?,effect=?,reconciliation_state=?,terminal_stop_reason=?,terminal_at_ms=MAX(admitted_at_ms,?),updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND stage!=?",
             encode_enum(ProviderOperationStage::Terminal)?, encode_enum(effect)?,
             encode_enum(reconciliation_state)?, encoded_stop_reason, terminal_at_ms, terminal_at_ms,
             operation_id.as_str(), encode_enum(ProviderOperationStage::Terminal)?,
        )
        .execute_as_transaction(self)
        .await?;
        self.transition_result(operation_id, result.rows_affected(), |record| {
            record.stage == ProviderOperationStage::Terminal
                && record.effect == effect
                && record.reconciliation_state == reconciliation_state
                && record.terminal_stop_reason == terminal_stop_reason
                && record.terminal_at_ms.is_some()
        })
        .await
    }

    /// The caller checks custody and reads this row under the same store guard.
    /// An external provider cannot receive a send before the dispatch mark commits.
    pub async fn reconcile_unowned_operation(
        &mut self,
        record: ProviderOperationRecord,
        observed_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        if record.reconciliation_state != ProviderReconciliationState::Unresolved {
            return Ok(record);
        }
        if matches!(
            record.binding,
            ConversationBindingIdentity::ExternalProvider { .. }
        ) && record.stage == ProviderOperationStage::Admitted
        {
            return self
                .record_terminal(
                    &record.operation_id,
                    ProviderOperationEffect::None,
                    ProviderReconciliationState::Confirmed,
                    None,
                    observed_at_ms,
                )
                .await;
        }
        // Keep an unresolved native Antigravity session available for recovery.
        if record.antigravity_account_id.is_some()
            && record.target.is_some()
            && record.stage == ProviderOperationStage::MayHaveDispatched
        {
            return Ok(record);
        }
        self.record_not_reconcilable(&record.operation_id, observed_at_ms)
            .await
    }

    pub async fn record_not_reconcilable(
        &mut self,
        operation_id: &OperationId,
        observed_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET stage=?,reconciliation_state=?,terminal_at_ms=COALESCE(terminal_at_ms,MAX(admitted_at_ms,?)),updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND reconciliation_state=?",
             encode_enum(ProviderOperationStage::Terminal)?,
             encode_enum(ProviderReconciliationState::NotReconcilable)?, observed_at_ms,
             observed_at_ms, operation_id.as_str(),
             encode_enum(ProviderReconciliationState::Unresolved)?,
        )
        .execute_as_transaction(self)
        .await?;
        self.transition_result(operation_id, result.rows_affected(), |record| {
            record.stage == ProviderOperationStage::Terminal
                && record.reconciliation_state == ProviderReconciliationState::NotReconcilable
                && record.terminal_at_ms.is_some()
        })
        .await
    }

    pub async fn confirm_recorded_target(
        &mut self,
        operation_id: &OperationId,
        observed_at_ms: i64,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        let result = sqlx::query!(
            "UPDATE provider_operations
             SET stage=?,effect=?,reconciliation_state=?,
                 terminal_at_ms=COALESCE(terminal_at_ms,MAX(admitted_at_ms,?)),
                 updated_at_ms=MAX(updated_at_ms,admitted_at_ms,?)
             WHERE operation_id=? AND target_session_id IS NOT NULL
               AND stage!=? AND reconciliation_state!=?",
            encode_enum(ProviderOperationStage::Terminal)?,
            encode_enum(ProviderOperationEffect::Applied)?,
            encode_enum(ProviderReconciliationState::Confirmed)?,
            observed_at_ms,
            observed_at_ms,
            operation_id.as_str(),
            encode_enum(ProviderOperationStage::Admitted)?,
            encode_enum(ProviderReconciliationState::Confirmed)?,
        )
        .execute_as_transaction(self)
        .await?;
        self.transition_result(operation_id, result.rows_affected(), |record| {
            record.stage == ProviderOperationStage::Terminal
                && record.effect == ProviderOperationEffect::Applied
                && record.reconciliation_state == ProviderReconciliationState::Confirmed
                && record.target.is_some()
        })
        .await
    }

    /// Terminal operations retention may delete, oldest first, settled before `before_ms`:
    /// the one rule the prune deletes by and the due read arms by.
    ///
    /// A row whose id or time cannot be read is passed over and stays in the store. It never
    /// counts toward `limit`, so any number of them cannot hide the operations after them.
    async fn retention_candidates(
        &mut self,
        before_ms: i64,
        limit: i64,
    ) -> Result<Vec<(OperationId, i64)>, ProviderOperationStoreError> {
        let wanted =
            usize::try_from(limit).map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        let candidates = sqlx::query!(
            r#"SELECT operation_id, terminal_at_ms AS "terminal_at_ms!" FROM provider_operations
             WHERE stage=? AND reconciliation_state!=? AND effect!=? AND terminal_at_ms<?
             ORDER BY terminal_at_ms,operation_id LIMIT ?"#,
            encode_enum(ProviderOperationStage::Terminal)?,
            encode_enum(ProviderReconciliationState::Unresolved)?,
            encode_enum(ProviderOperationEffect::Unknown)?,
            before_ms,
            -1_i64,
        );
        // Raw rows in index order: a column that does not decode is one row's fault here, where
        // the typed query would end the whole read.
        let mut rows = self.connection_mut().await?.fetch(candidates);
        let mut readable = Vec::new();
        let mut unreadable = 0_u64;
        while readable.len() < wanted {
            let next = std::future::poll_fn(|context| rows.as_mut().poll_next(context)).await;
            let Some(row) = next.transpose()? else {
                break;
            };
            let operation_id = row
                .try_get::<String, _>("operation_id")
                .ok()
                .and_then(|operation_id| OperationId::try_from(operation_id).ok());
            let terminal_at_ms = row
                .try_get::<i64, _>("terminal_at_ms!")
                .ok()
                .filter(|settled| first_retention_ms(*settled, None, 0).is_ok());
            match (operation_id, terminal_at_ms) {
                (Some(operation_id), Some(terminal_at_ms)) => {
                    readable.push((operation_id, terminal_at_ms));
                }
                _ => unreadable = unreadable.saturating_add(1),
            }
        }
        drop(rows);
        if unreadable > 0 && !self.reported_invalid_retention_ids {
            self.reported_invalid_retention_ids = true;
            tracing::warn!(
                unreadable,
                "provider operation retention passed over rows whose id or time cannot be read"
            );
        }
        Ok(readable)
    }

    /// The first moment at or after `now_ms` when retention may delete an operation the
    /// store holds now, or `None` when it holds none retention could ever delete. An
    /// operation in `protected_operation_ids` is still live in the supervisor and is
    /// skipped; the supervisor's completion signal tells the caller when that ends.
    pub async fn retention_due_ms(
        &mut self,
        now_ms: i64,
        retention_days_override: Option<NonZeroU32>,
        protected_operation_ids: &HashSet<OperationId>,
    ) -> Result<Option<i64>, ProviderOperationStoreError> {
        if now_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        // Only protected operations can come before the oldest one retention may take.
        let limit = i64::try_from(protected_operation_ids.len())
            .ok()
            .and_then(|protected| protected.checked_add(1))
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
        self.retention_candidates(i64::MAX, limit)
            .await?
            .into_iter()
            .find(|(operation_id, _)| !protected_operation_ids.contains(operation_id))
            .map(|(_, terminal_at_ms)| {
                first_retention_ms(terminal_at_ms, retention_days_override, now_ms)
            })
            .transpose()
    }

    pub async fn prune_terminal_before(
        &mut self,
        cutoff_ms: i64,
        protected_operation_ids: &HashSet<OperationId>,
    ) -> Result<u64, ProviderOperationStoreError> {
        // Protected operations are read past, so they can never use up the batch: the
        // operation the due read found is always among the candidates. A batch still
        // removes at most RETENTION_BATCH_LIMIT operations.
        let limit = i64::try_from(protected_operation_ids.len())
            .ok()
            .and_then(|protected| protected.checked_add(RETENTION_BATCH_LIMIT))
            .ok_or(ProviderOperationStoreError::InvalidRecord)?;
        let batch = usize::try_from(RETENTION_BATCH_LIMIT)
            .map_err(|_| ProviderOperationStoreError::InvalidRecord)?;
        let candidates = self.retention_candidates(cutoff_ms, limit).await?;
        let mut transaction = self.transaction(TransactionStart::Deferred).await?;
        let mut removed = 0_u64;
        for (typed_id, _) in candidates
            .into_iter()
            .filter(|(operation_id, _)| !protected_operation_ids.contains(operation_id))
            .take(batch)
        {
            let operation_id = typed_id.as_str();
            removed = removed.saturating_add(
                sqlx::query!(
                    "DELETE FROM provider_operations
                     WHERE operation_id=? AND stage=? AND reconciliation_state!=? AND effect!=? AND terminal_at_ms<?",
                    operation_id,
                    encode_enum(ProviderOperationStage::Terminal)?,
                    encode_enum(ProviderReconciliationState::Unresolved)?,
                    encode_enum(ProviderOperationEffect::Unknown)?,
                    cutoff_ms,
                )
                .execute(&mut *transaction)
                .await?
                .rows_affected(),
            );
        }
        transaction.commit().await?;
        Ok(removed)
    }

    async fn transition_result(
        &mut self,
        operation_id: &OperationId,
        rows_affected: u64,
        matches_requested_state: impl FnOnce(&ProviderOperationRecord) -> bool,
    ) -> Result<ProviderOperationRecord, ProviderOperationStoreError> {
        let record = self
            .inspect(operation_id)
            .await?
            .ok_or(ProviderOperationStoreError::NotFound)?;
        if rows_affected == 1 || matches_requested_state(&record) {
            Ok(record)
        } else {
            Err(ProviderOperationStoreError::TransitionConflict)
        }
    }
}

#[cfg(test)]
#[path = "provider_operation_transitions_test.rs"]
mod tests;
