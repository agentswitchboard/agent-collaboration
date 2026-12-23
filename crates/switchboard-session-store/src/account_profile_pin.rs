use crate::{
    ProviderOperationStore, ProviderOperationStoreError as Error,
    provider_operation_record::{decode_pin, valid_pin},
};
use collaboration_protocol::SessionRef;
use sqlite_storage_maintenance::TransactionStart;
use sqlx::SqliteConnection;
use uuid::Uuid;

enum Address<'a> {
    Provider(&'a SessionRef),
    Central(Uuid),
}

impl ProviderOperationStore {
    pub async fn account_profile_pin(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<Uuid>, Error> {
        read_pin(&mut self.connection, Address::Provider(target)).await
    }

    pub async fn account_profile_pin_by_central_session(
        &mut self,
        central_session_id: Uuid,
    ) -> Result<Option<Uuid>, Error> {
        read_pin(&mut self.connection, Address::Central(central_session_id)).await
    }

    pub async fn pin_account_profile_if_absent(
        &mut self,
        target: &SessionRef,
        profile_id: Uuid,
    ) -> Result<Uuid, Error> {
        self.pin_once(Address::Provider(target), profile_id).await
    }

    pub async fn pin_account_profile_by_central_session_if_absent(
        &mut self,
        central_session_id: Uuid,
        profile_id: Uuid,
    ) -> Result<Uuid, Error> {
        self.pin_once(Address::Central(central_session_id), profile_id)
            .await
    }

    async fn pin_once(&mut self, address: Address<'_>, profile_id: Uuid) -> Result<Uuid, Error> {
        let profile = checked_uuid(profile_id)?;
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        match address {
            Address::Provider(target) => {
                let service = String::from(target.endpoint.service_id.clone());
                let endpoint = String::from(target.endpoint.endpoint_id.clone());
                let session = String::from(target.session_id.clone());
                sqlx::query!(
                    "UPDATE provider_session_records SET account_profile_id=?
                     WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
                       AND account_profile_id IS NULL",
                    profile,
                    service,
                    endpoint,
                    session
                )
                .execute(&mut *tx)
                .await?;
            }
            Address::Central(id) => {
                let central = checked_uuid(id)?;
                sqlx::query!(
                    "UPDATE provider_session_records SET account_profile_id=?
                     WHERE central_session_id=? AND account_profile_id IS NULL",
                    profile,
                    central
                )
                .execute(&mut *tx)
                .await?;
            }
        }
        let winner = read_pin(&mut tx, address).await?.ok_or(Error::NotFound)?;
        tx.commit().await?;
        Ok(winner)
    }
}

fn checked_uuid(id: Uuid) -> Result<String, Error> {
    valid_pin(id)
        .then(|| id.to_string())
        .ok_or(Error::InvalidRecord)
}

async fn read_pin(
    connection: &mut SqliteConnection,
    address: Address<'_>,
) -> Result<Option<Uuid>, Error> {
    let raw = match address {
        Address::Provider(target) => {
            let service = String::from(target.endpoint.service_id.clone());
            let endpoint = String::from(target.endpoint.endpoint_id.clone());
            let session = String::from(target.session_id.clone());
            sqlx::query!(
                "SELECT account_profile_id FROM provider_session_records
                 WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?",
                service,
                endpoint,
                session
            )
            .fetch_optional(connection)
            .await?
            .and_then(|row| row.account_profile_id)
        }
        Address::Central(id) => {
            let central = checked_uuid(id)?;
            sqlx::query!(
                "SELECT account_profile_id FROM provider_session_records
                 WHERE central_session_id=?",
                central
            )
            .fetch_optional(connection)
            .await?
            .and_then(|row| row.account_profile_id)
        }
    };
    decode_pin(raw)
}
