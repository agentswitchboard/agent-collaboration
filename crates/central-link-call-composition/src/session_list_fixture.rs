//! Test-support helper to invoke `SessionService::list_sessions` (`SessionList`) on an
//! organization's owning Central transaction across Tokio and Workerd.
use crate::OrganizationLoan;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_actor_identity::{
    ListSessionsRequest, SessionListError, SessionListMode, SessionListPageSize, SessionListScope,
    SessionService,
};
use fleet_identity_protocol::OrganizationId;
use fleet_lent_transaction::CentralTransaction;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::CentralSessionId;

pub async fn list_organization_sessions_for_test<T, Db>(
    loan: &mut OrganizationLoan<T>,
    organization_id: &OrganizationId,
    now_unix_millis: i64,
) -> Result<Vec<CentralSessionId>, StoreFailure>
where
    T: CentralTransaction<Database = Db>,
    Db: Database,
    Db::Arguments: IntoArguments<Db>,
    String: Type<Db> + for<'q> Encode<'q, Db> + for<'r> Decode<'r, Db>,
    Option<String>: Type<Db> + for<'q> Encode<'q, Db> + for<'r> Decode<'r, Db>,
    Option<i64>: Type<Db> + for<'r> Decode<'r, Db>,
    i64: Type<Db> + for<'q> Encode<'q, Db> + for<'r> Decode<'r, Db>,
    for<'r> &'r str: ColumnIndex<Db::Row>,
{
    let now =
        EngineTime::from_timestamp_millis(now_unix_millis).ok_or(StoreFailure::Unavailable)?;
    let page = SessionService::in_transaction(loan)
        .list_sessions(
            organization_id,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::All,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            now,
        )
        .await
        .map_err(|error| match error {
            SessionListError::Store(failure) => failure,
            SessionListError::WrongOrganization
            | SessionListError::CursorMismatch
            | SessionListError::InvalidCursor
            | SessionListError::TimeOutOfRange => StoreFailure::Unavailable,
        })?;
    Ok(page
        .sessions
        .into_iter()
        .map(|entry| entry.session_id)
        .collect())
}
