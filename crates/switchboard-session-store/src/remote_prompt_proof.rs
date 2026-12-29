//! A remote caller is bound once, and only an applied prompt can name a saved reply.
use super::{
    ProviderOperationStore, ProviderOperationStoreError as Error, TransactionStart, encode_enum,
};
use collaboration_protocol::{
    OperationId, ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage, SessionRef,
};
use workspace_ids::CentralSessionId;

impl ProviderOperationStore {
    pub async fn bind_remote_prompt(
        &mut self,
        operation: &OperationId,
        target: &SessionRef,
        caller: &CentralSessionId,
        reply: Option<(&str, uuid::Uuid)>,
    ) -> Result<(), Error> {
        let mut tx = self.transaction(TransactionStart::Immediate).await?;
        let row = Self::read_operation(&mut tx, operation)
            .await?
            .ok_or(Error::TransitionConflict)?;
        if row.target.as_ref() != Some(target)
            || row.operation_kind != ProviderOperationKind::ConversationPrompt
            || row
                .caller_central_session_id
                .as_ref()
                .is_some_and(|saved| saved != caller)
        {
            return Err(Error::TransitionConflict);
        }
        let (turn, history) = match reply {
            Some((turn, history))
                if row.caller_central_session_id.as_ref() == Some(caller)
                    && row.stage == ProviderOperationStage::Terminal
                    && row.effect == ProviderOperationEffect::Applied
                    && row.turn_id.is_none() =>
            {
                (Some(turn), Some(history.to_string()))
            }
            None if row.stage != ProviderOperationStage::Terminal
                && row.caller_central_session_id.is_none() =>
            {
                (None, None)
            }
            _ => return Err(Error::TransitionConflict),
        };
        let result = sqlx::query!(
"UPDATE provider_operations SET caller_central_session_id=?,turn_id=?,history_id=? WHERE operation_id=? AND operation_kind=?",
caller.as_str(),turn,history,operation.as_str(),encode_enum(ProviderOperationKind::ConversationPrompt)?,
).execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(Error::TransitionConflict);
        }
        Self::read_operation(&mut tx, operation)
            .await?
            .ok_or(Error::TransitionConflict)?;
        tx.commit().await?;
        Ok(())
    }
}
