//! Saved provider state is independent of harness activity and registration custody.
use crate::{
    ProviderOperationStore, ProviderOperationStoreError as Error,
    provider_session_registration::decode_provider_target,
};
use collaboration_protocol::SessionRef;
use sqlite_storage_maintenance::TransactionStart;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderSessionBinding, ReadableProviderRegistration,
    SessionDesiredState,
};
use workspace_ids::SessionId;

pub(super) fn decode_desired_state(
    state: &str,
    closed_at_ms: Option<i64>,
) -> Result<SessionDesiredState, Error> {
    match (state, closed_at_ms) {
        ("open", None) => Ok(SessionDesiredState::Open),
        ("closed", Some(closed_at_ms)) if closed_at_ms >= 0 => {
            Ok(SessionDesiredState::Closed { closed_at_ms })
        }
        ("archived", None) => Ok(SessionDesiredState::Archived),
        _ => Err(Error::InvalidRecord),
    }
}

pub(super) fn decode_work_state(
    desired_state: &str,
    closed_at_ms: Option<i64>,
    closed_count: i64,
    registration_phase: Option<&str>,
    attachment_generation: Option<i64>,
) -> Result<(SessionDesiredState, u64), Error> {
    if registration_phase == Some("registered") && attachment_generation.is_some() {
        return Err(Error::SettlementPending);
    }
    Ok((
        decode_desired_state(desired_state, closed_at_ms)?,
        u64::try_from(closed_count).map_err(|_| Error::InvalidRecord)?,
    ))
}

impl ProviderOperationStore {
    /// Includes legacy rows and terminal records whose credentials have been removed.
    pub async fn session_desired_state_by_id(
        &mut self,
        session_id: &SessionId,
    ) -> Result<Option<SessionDesiredState>, Error> {
        Ok(self
            .session_state_with_closures_by_id(session_id)
            .await?
            .map(|(state, _)| state))
    }

    /// Read the state and its local closure count from the same snapshot.
    pub async fn session_state_with_closures_by_id(
        &mut self,
        session_id: &SessionId,
    ) -> Result<Option<(SessionDesiredState, u64)>, Error> {
        let id = session_id.as_str();
        let rows = sqlx::query_file!("src/queries/session_desired_state_by_id.sql", id)
            .fetch_all(self.connection_mut().await?)
            .await?;
        match rows.as_slice() {
            [] => Ok(None),
            [row] => decode_work_state(
                &row.desired_state,
                row.closed_at_ms,
                row.closed_count,
                row.registration_phase.as_deref(),
                row.attachment_generation,
            )
            .map(Some),
            _ => Err(Error::SessionIdCollision),
        }
    }

    /// Apply Central's confirmed state. Archive is written only by settlement.
    pub async fn set_session_desired_state(
        &mut self,
        target: &SessionRef,
        desired_state: SessionDesiredState,
        updated_at_ms: i64,
    ) -> Result<bool, Error> {
        if updated_at_ms < 0 {
            return Err(Error::InvalidRecord);
        }
        let (tag, closed_at) = match desired_state {
            SessionDesiredState::Open => ("open", None),
            SessionDesiredState::Closed { closed_at_ms } if closed_at_ms >= 0 => {
                ("closed", Some(closed_at_ms))
            }
            SessionDesiredState::Closed { .. } => return Err(Error::InvalidRecord),
            SessionDesiredState::Archived => return Err(Error::TransitionConflict),
        };
        let service = String::from(target.endpoint.service_id.clone());
        let endpoint = String::from(target.endpoint.endpoint_id.clone());
        let id = String::from(target.session_id.clone());
        self.note_binding_write(&id);
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let Some(row) = sqlx::query_file!(
            "src/queries/read_desired_state_for_update.sql",
            service,
            endpoint,
            id
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            tx.rollback().await?;
            return Ok(false);
        };
        let before = decode_desired_state(&row.desired_state, row.closed_at_ms)?;
        if !matches!(row.registration_phase.as_deref(), None | Some("registered"))
            || before == SessionDesiredState::Archived
        {
            return Err(Error::TransitionConflict);
        }
        if before != desired_state {
            let closure = i64::from(matches!(
                (before, desired_state),
                (
                    SessionDesiredState::Open,
                    SessionDesiredState::Closed { .. }
                )
            ));
            let updated = sqlx::query_file!(
                "src/queries/set_session_desired_state.sql",
                tag,
                closed_at,
                updated_at_ms,
                closure,
                service,
                endpoint,
                id
            )
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() != 1 {
                return Err(Error::TransitionConflict);
            }
        }
        tx.commit().await?;
        Ok(true)
    }

    /// Reconnect reconciliation needs only the closed rows for this enrollment.
    pub async fn closed_provider_sessions(
        &mut self,
        enrollment_id: &str,
    ) -> Result<Vec<ReadableProviderRegistration>, Error> {
        let rows = sqlx::query(include_str!("queries/closed_provider_sessions.sql"))
            .bind(enrollment_id)
            .fetch_all(self.connection_mut().await?)
            .await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                decode_closed_registration(row)
                    .inspect_err(|_| {
                        tracing::warn!(
                            table = "provider_session_records",
                            row_id = "unreadable",
                            reason = "invalid_closed_session"
                        )
                    })
                    .ok()
            })
            .collect())
    }
}

fn decode_closed_registration(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ReadableProviderRegistration, Error> {
    use sqlx::Row;
    decode_desired_state("closed", row.try_get("closed_at_ms")?)?;
    let attachment: ProviderRegistrationAttachment =
        serde_json::from_str(row.try_get("registration_attachment_json")?)
            .map_err(|_| Error::InvalidRecord)?;
    let central_session_id = row
        .try_get::<&str, _>("central_session_id")?
        .parse()
        .map_err(|_| Error::InvalidRecord)?;
    Ok(ReadableProviderRegistration {
        target: decode_provider_target(
            row.try_get("target_service_id")?,
            row.try_get("target_endpoint_id")?,
            row.try_get("target_session_id")?,
        )?,
        attachment,
        binding: ProviderSessionBinding::new(central_session_id),
    })
}

#[cfg(test)]
#[path = "session_desired_state_test.rs"]
mod tests;
