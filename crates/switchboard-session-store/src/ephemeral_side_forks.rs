//! Durable cleanup obligations for harness forks, scoped to their owning endpoint.
use crate::{
    ProviderOperationStore, ProviderOperationStoreError as Error,
    provider_operation_store::OneStatementWrite,
};
use collaboration_protocol::{EndpointRef, SessionId};
use uuid::{Uuid, Variant};

fn harness_id(value: String) -> Result<String, Error> {
    SessionId::try_from(value)
        .map(String::from)
        .map_err(|_| Error::InvalidIdentity)
}

impl ProviderOperationStore {
    pub async fn record_ephemeral_fork(
        &mut self,
        endpoint: &EndpointRef,
        harness_session_id: &str,
        fork_id: &str,
        now_ms: i64,
    ) -> Result<(), Error> {
        let uuid = Uuid::try_parse(fork_id).map_err(|_| Error::InvalidIdentity)?;
        if uuid.get_version_num() != 7
            || uuid.get_variant() != Variant::RFC4122
            || uuid.hyphenated().to_string() != fork_id
        {
            return Err(Error::InvalidIdentity);
        }
        let service = String::from(endpoint.service_id.clone());
        let adapter = String::from(endpoint.endpoint_id.clone());
        let session = harness_id(harness_session_id.to_owned())?;
        sqlx::query_file!(
            "src/queries/record_ephemeral_fork.sql",
            fork_id,
            service,
            adapter,
            session,
            now_ms,
            now_ms
        )
        .execute_as_transaction(self)
        .await?;
        Ok(())
    }

    pub async fn clear_ephemeral_fork(
        &mut self,
        endpoint: &EndpointRef,
        harness_session_id: &str,
    ) -> Result<(), Error> {
        let service = String::from(endpoint.service_id.clone());
        let adapter = String::from(endpoint.endpoint_id.clone());
        let session = harness_id(harness_session_id.to_owned())?;
        sqlx::query_file!(
            "src/queries/clear_ephemeral_fork.sql",
            service,
            adapter,
            session
        )
        .execute_as_transaction(self)
        .await?;
        Ok(())
    }

    pub async fn pending_ephemeral_forks(
        &mut self,
        endpoint: &EndpointRef,
    ) -> Result<Vec<String>, Error> {
        let service = String::from(endpoint.service_id.clone());
        let adapter = String::from(endpoint.endpoint_id.clone());
        use sqlx::Row;
        let rows = sqlx::query(include_str!("queries/pending_ephemeral_forks.sql"))
            .bind(service)
            .bind(adapter)
            .fetch_all(self.connection_mut().await?)
            .await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                row.try_get("harness_session_id")
                    .map_err(Error::from)
                    .and_then(harness_id)
                    .inspect_err(|_| {
                        tracing::warn!(
                            table = "ephemeral_side_forks",
                            row_id = "unreadable",
                            reason = "invalid_harness_id"
                        )
                    })
                    .ok()
            })
            .collect())
    }
}

#[cfg(test)]
#[path = "ephemeral_side_forks_test.rs"]
mod tests;
