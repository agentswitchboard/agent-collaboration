//! The Rex pane of each admitted chat, kept beside the chat's credential.
use crate::{
    CredentialsStore, SessionCredentialStoreError as Error,
    rex_pane_binding::{RexPaneRow, StoredRexPane, StoredRexPanes},
};
use sqlite_storage_maintenance::TransactionStart;
use uuid::Uuid;

/// The most rows that saving leaves. A chat that loses its row gets it back with its next command.
pub const MOST_REX_PANES: u32 = 500;

impl CredentialsStore {
    /// Keeps the pane of an open chat in place of its earlier one, and in place of another chat
    /// in the same pane. Refused for a chat without an open credential on this Mac.
    pub async fn save_rex_pane(&mut self, pane: &StoredRexPane) -> Result<(), Error> {
        let (binding_id, instance_id) = (
            pane.binding_id.to_string(),
            pane.rex_instance_id.to_string(),
        );
        let program = pane.agent_program.as_str();
        let session_id = pane.session.session_id.as_str();
        let machine_id = pane.session.machine_id.as_str();
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        sqlx::query_file!(
            "src/queries/remove_other_chat_in_rex_pane.sql",
            pane.rex_server,
            pane.rex_block_id,
            session_id,
        )
        .execute(&mut *transaction)
        .await?;
        let saved = sqlx::query_file!(
            "src/queries/save_rex_pane_binding.sql",
            binding_id,
            program,
            pane.rex_server,
            pane.rex_block_id,
            pane.rex_session_id,
            instance_id,
            pane.program_pid,
            pane.program_started_at_ms,
            pane.program_name,
            pane.bound_at_ms,
            pane.bound_at_ms,
            session_id,
            machine_id,
        )
        .execute(&mut *transaction)
        .await?;
        if saved.rows_affected() != 1 {
            transaction.rollback().await?;
            return Err(Error::NotFound);
        }
        let others = MOST_REX_PANES - 1;
        sqlx::query_file!(
            "src/queries/remove_oldest_rex_panes.sql",
            binding_id,
            others
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn is_rex_pane_saved(&mut self, binding_id: Uuid) -> Result<bool, Error> {
        let binding_id = binding_id.to_string();
        let row = sqlx::query_file!("src/queries/rex_pane_binding_is_saved.sql", binding_id)
            .fetch_one(self.connection_mut().await?)
            .await?;
        Ok(row.saved == 1)
    }

    /// All saved panes, at most [`MOST_REX_PANES`]. One damaged row does not hide the others.
    pub async fn rex_panes(&mut self) -> Result<StoredRexPanes, Error> {
        let rows = sqlx::query(include_str!("queries/rex_pane_bindings.sql"))
            .fetch_all(self.connection_mut().await?)
            .await?;
        let total = rows.len();
        let panes: Vec<_> = rows
            .into_iter()
            .filter_map(|row| {
                use sqlx::FromRow;
                RexPaneRow::from_row(&row)
                    .map_err(Error::from)
                    .and_then(RexPaneRow::decode)
                    .inspect_err(|_| {
                        tracing::warn!(
                            table = "rex_pane_bindings",
                            row_id = "unreadable",
                            reason = "invalid_pane"
                        )
                    })
                    .ok()
            })
            .collect();
        Ok(StoredRexPanes {
            unreadable: total - panes.len(),
            panes,
        })
    }

    /// Forgets one pane. A newer binding of the same chat has another id and stays.
    pub async fn remove_rex_pane(&mut self, binding_id: Uuid) -> Result<bool, Error> {
        let binding_id = binding_id.to_string();
        let mut transaction = self.transaction(TransactionStart::Immediate).await?;
        let removed = sqlx::query_file!("src/queries/remove_rex_pane_binding.sql", binding_id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(removed.rows_affected() == 1)
    }
}

#[cfg(test)]
#[path = "rex_pane_binding_cost_test.rs"]
mod cost;
#[cfg(test)]
#[path = "rex_pane_binding_store_test.rs"]
mod tests;
