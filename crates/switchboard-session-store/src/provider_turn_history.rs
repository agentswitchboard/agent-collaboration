//! Persist activity independently from session setup and operation settlement.
use super::{OneStatementWrite, ProviderOperationStore, ProviderOperationStoreError, SessionRef};
use sqlx::{Executor, Row, sqlite::SqliteRow};
use switchboard_session_store_contracts::{ProviderTurnHistory, StoreFuture};

#[derive(Debug, PartialEq, Eq)]
pub struct PendingRestartTurn {
    pub target: SessionRef,
    pub turn_id: String,
    pub agent_turn_id: Option<String>,
    pub recorded_at_ms: i64,
}

fn validate_restart_turn(
    turn_id: &str,
    input: Option<&str>,
    recorded_at_ms: i64,
) -> Result<(), ProviderOperationStoreError> {
    if turn_id.is_empty() || turn_id.contains('\0') || recorded_at_ms < 0 {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    if let Some(input) = input {
        validate_input_id(input)?;
    }
    Ok(())
}

fn decode_pending_restart_turn(
    row: &SqliteRow,
) -> Result<PendingRestartTurn, ProviderOperationStoreError> {
    let turn_id: String = row.try_get("pending_restart_turn_id")?;
    let agent_turn_id: Option<String> = row.try_get("pending_restart_input_id")?;
    let recorded_at_ms = row
        .try_get::<Option<i64>, _>("pending_restart_recorded_at_ms")?
        .ok_or(ProviderOperationStoreError::InvalidRecord)?;
    validate_restart_turn(&turn_id, agent_turn_id.as_deref(), recorded_at_ms)?;
    Ok(PendingRestartTurn {
        target: crate::provider_session_registration::decode_provider_target(
            row.try_get("target_service_id")?,
            row.try_get("target_endpoint_id")?,
            row.try_get("target_session_id")?,
        )?,
        turn_id,
        agent_turn_id,
        recorded_at_ms,
    })
}

impl ProviderOperationStore {
    pub async fn record_pending_restart_turn(
        &mut self,
        target: &SessionRef,
        turn_id: &str,
        agent_turn_id: Option<&str>,
        recorded_at_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        validate_restart_turn(turn_id, agent_turn_id, recorded_at_ms)?;
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        self.note_binding_write(&session);
        sqlx::query_file!(
            "src/queries/record_pending_restart_turn.sql",
            turn_id,
            agent_turn_id,
            recorded_at_ms,
            service,
            endpoint,
            session,
        )
        .execute_as_transaction(self)
        .await?;
        Ok(())
    }

    pub async fn take_pending_restart_turns(
        &mut self,
    ) -> Result<Vec<PendingRestartTurn>, ProviderOperationStoreError> {
        let _ = self.binding_writes.send(None);
        let mut tx = self
            .transaction(sqlite_storage_maintenance::TransactionStart::Immediate)
            .await?;
        // Keep the checked query, but decode columns per row so one bad value cannot abort the batch.
        let query = sqlx::query_file!("src/queries/pending_restart_turns.sql");
        let rows = tx.fetch_all(query).await?;
        let mut turns = Vec::with_capacity(rows.len());
        for row in rows {
            match decode_pending_restart_turn(&row) {
                Ok(turn) => turns.push(turn),
                Err(error) => tracing::warn!(%error, "skipping unreadable pending restart turn"),
            }
        }
        sqlx::query_file!("src/queries/clear_pending_restart_turns.sql")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(turns)
    }
}
impl ProviderTurnHistory for ProviderOperationStore {
    fn read_end<'a>(&'a mut self, target: &'a SessionRef) -> StoreFuture<'a, Option<i64>> {
        Box::pin(async move {
            self.last_real_turn_ended_at(target)
                .await
                .map_err(Into::into)
        })
    }
    fn save_end<'a>(&'a mut self, target: &'a SessionRef, ended_at_ms: i64) -> StoreFuture<'a, ()> {
        Box::pin(async move {
            self.record_last_real_turn_ended_at(target, ended_at_ms)
                .await
                .map_err(Into::into)
        })
    }
}
impl ProviderOperationStore {
    pub async fn last_real_turn_ended_at(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<i64>, ProviderOperationStoreError> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        let end = sqlx::query_scalar!(
            "SELECT last_real_turn_ended_at_ms FROM provider_session_records
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND desired_state='open' AND (registration_phase IS NULL OR registration_phase='registered')",
            service, endpoint, session,
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        .flatten();
        if end.is_some_and(|value| value < 0) {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        Ok(end)
    }
    pub async fn record_last_real_turn_ended_at(
        &mut self,
        target: &SessionRef,
        ended_at_ms: i64,
    ) -> Result<(), ProviderOperationStoreError> {
        if ended_at_ms < 0 {
            return Err(ProviderOperationStoreError::InvalidRecord);
        }
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        self.note_binding_write(&session);
        let result = sqlx::query_file!(
            "src/queries/record_last_real_turn_ended_at.sql",
            ended_at_ms,
            service,
            endpoint,
            session,
        )
        .execute_as_transaction(self)
        .await?;
        if result.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::NotFound);
        }
        Ok(())
    }

    pub async fn record_last_warm_input_id(
        &mut self,
        target: &SessionRef,
        input_id: &str,
    ) -> Result<(), ProviderOperationStoreError> {
        validate_input_id(input_id)?;
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        self.note_binding_write(&session);
        let result = sqlx::query_file!(
            "src/queries/record_last_warm_input_id.sql",
            input_id,
            service,
            endpoint,
            session,
        )
        .execute_as_transaction(self)
        .await?;
        if result.rows_affected() != 1 {
            return Err(ProviderOperationStoreError::NotFound);
        }
        Ok(())
    }

    pub async fn last_warm_input_id(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<String>, ProviderOperationStoreError> {
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
        let input_id = sqlx::query_scalar!(
            "SELECT last_warm_input_id FROM provider_session_records
             WHERE target_service_id = ? AND target_endpoint_id = ? AND target_session_id = ?",
            service,
            endpoint,
            session,
        )
        .fetch_optional(self.connection_mut().await?)
        .await?
        .flatten();
        if let Some(value) = input_id.as_deref() {
            validate_input_id(value)?;
        }
        Ok(input_id)
    }
}

fn validate_input_id(input_id: &str) -> Result<(), ProviderOperationStoreError> {
    if input_id.is_empty() || input_id.contains('\0') {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    Ok(())
}
