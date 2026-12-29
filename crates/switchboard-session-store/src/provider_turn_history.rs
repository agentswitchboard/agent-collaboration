//! Persist activity independently from session setup and operation settlement.
use super::{OneStatementWrite, ProviderOperationStore, ProviderOperationStoreError, SessionRef};
use switchboard_session_store_contracts::{ProviderTurnHistory, StoreFuture};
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
        .fetch_optional(&mut self.connection)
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
        validate_warm_input_id(input_id)?;
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let session = String::from(target.session_id.clone());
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
        .fetch_optional(&mut self.connection)
        .await?
        .flatten();
        if let Some(value) = input_id.as_deref() {
            validate_warm_input_id(value)?;
        }
        Ok(input_id)
    }
}

fn validate_warm_input_id(input_id: &str) -> Result<(), ProviderOperationStoreError> {
    if input_id.is_empty() || input_id.contains('\0') {
        return Err(ProviderOperationStoreError::InvalidRecord);
    }
    Ok(())
}
