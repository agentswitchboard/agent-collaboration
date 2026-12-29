//! Durable state for admitted interactive sessions, fenced by attachment generation.
use crate::{
    CredentialsStore, SessionCredentialStoreError as Error, StoredCredentialState,
    StoredSessionCredential, session_credential::CredentialRow,
};
use sqlite_storage_maintenance::TransactionStart;
use workspace_ids::{CentralSessionId, SessionId};

impl CredentialsStore {
    /// Read the admission decision without loading an encrypted credential.
    pub async fn session_desired_state_by_id(
        &mut self,
        session_id: &SessionId,
    ) -> Result<Option<StoredCredentialState>, Error> {
        let id = session_id.as_str();
        sqlx::query_file!("src/queries/session_desired_state_by_id.sql", id)
            .fetch_optional(self.connection_mut().await?)
            .await?
            .map(|row| StoredCredentialState::decode(&row.desired_state, row.closed_at_ms))
            .transpose()
    }

    pub async fn set_session_desired_state(
        &mut self,
        central_session_id: &CentralSessionId,
        attachment_generation: i64,
        desired_state: StoredCredentialState,
        updated_at_ms: i64,
    ) -> Result<bool, Error> {
        if attachment_generation < 1 || updated_at_ms < 0 {
            return Err(Error::InvalidRecord);
        }
        let (tag, closed_at) = match desired_state {
            StoredCredentialState::Open => ("open", None),
            StoredCredentialState::Closed { closed_at_ms } if closed_at_ms >= 0 => {
                ("closed", Some(closed_at_ms))
            }
            StoredCredentialState::Closed { .. } => return Err(Error::InvalidRecord),
            StoredCredentialState::Archived => ("archived", None),
        };
        let id = central_session_id.as_str();
        let writes = self.binding_writes.clone();
        let (mut tx, commits) = self
            .transaction_with_signal(TransactionStart::Immediate)
            .await?;
        let Some(row) = sqlx::query_file!("src/queries/read_desired_state_for_update.sql", id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            tx.rollback().await?;
            return Ok(false);
        };
        if row.attachment_generation != attachment_generation {
            return Err(Error::StaleAttachmentGeneration {
                current: row.attachment_generation,
                incoming: attachment_generation,
            });
        }
        let before = StoredCredentialState::decode(&row.desired_state, row.closed_at_ms)?;
        if before != desired_state {
            if let Some(row) = sqlx::query_file!("src/queries/session_binding_id.sql", id)
                .fetch_optional(&mut *tx)
                .await?
            {
                let _ = writes.send(row.agent_session_id.parse().ok());
            }
            let updated = sqlx::query_file!(
                "src/queries/set_session_desired_state.sql",
                tag,
                closed_at,
                updated_at_ms,
                id,
                attachment_generation
            )
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() != 1 {
                return Err(Error::TransitionConflict);
            }
            // No message reaches a chat that is not open, so the Router need not know its pane.
            if desired_state != StoredCredentialState::Open {
                sqlx::query_file!("src/queries/remove_rex_pane_of_chat.sql", id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        Self::commit_session_credential(tx, commits).await?;
        Ok(true)
    }

    pub async fn closed_session_credentials(
        &mut self,
        enrollment_id: &str,
    ) -> Result<Vec<StoredSessionCredential>, Error> {
        let rows = sqlx::query_file_as!(
            CredentialRow,
            "src/queries/closed_session_credentials.sql",
            enrollment_id
        )
        .fetch_all(self.connection_mut().await?)
        .await?;
        rows.into_iter().map(CredentialRow::decode).collect()
    }
}
