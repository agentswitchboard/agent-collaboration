use crate::ProviderOperationStoreError as Error;
use collaboration_protocol::SessionRef;
use sqlx::SqliteConnection;
use switchboard_session_store_contracts::{decode_pin, valid_pin};
use uuid::Uuid;

pub(crate) enum Address<'a> {
    Provider(&'a SessionRef),
    Central(Uuid),
}

pub(crate) async fn pin_once(
    connection: &mut SqliteConnection,
    address: Address<'_>,
    profile_id: Uuid,
) -> Result<Uuid, Error> {
    let profile = checked_uuid(profile_id)?;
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
            .execute(&mut *connection)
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
            .execute(&mut *connection)
            .await?;
        }
    }
    read_pin(connection, address).await?.ok_or(Error::NotFound)
}

fn checked_uuid(id: Uuid) -> Result<String, Error> {
    valid_pin(id)
        .then(|| id.to_string())
        .ok_or(Error::InvalidRecord)
}

pub(crate) async fn read_path(
    connection: &mut SqliteConnection,
    target: &SessionRef,
) -> Result<Option<switchboard_session_store_contracts::SavedSessionPath>, Error> {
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
    .map(|row| {
        row.account_profile_id
            .map(switchboard_session_store_contracts::RecordedAccountProfileId::try_from)
            .transpose()
            .map(Into::into)
            .map_err(|_| Error::InvalidRecord)
    })
    .transpose()
}

pub(crate) async fn read_pin(
    connection: &mut SqliteConnection,
    address: Address<'_>,
) -> Result<Option<Uuid>, Error> {
    let raw = match address {
        Address::Provider(target) => {
            return Ok(match read_path(connection, target).await? {
                Some(switchboard_session_store_contracts::SavedSessionPath::Account(id)) => {
                    Some(id.as_uuid())
                }
                Some(switchboard_session_store_contracts::SavedSessionPath::BeforeAccounts)
                | None => None,
            });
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
    decode_pin(raw).map_err(Error::from)
}
