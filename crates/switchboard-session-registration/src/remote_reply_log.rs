//! Remote reply reads require both the recorded caller and a saved turn of the same target.
use super::{
    OperationId, ProviderSessionRegistration, RemoteSessionRuntime, RuntimeFuture, SessionRef,
    stop_label,
};
use crate::remote_prompt_state::{RetainedAnswer as Answer, TargetPrompts};
use central_link_protocol::session_remote_ops_rpc::{
    PromptRemoteSessionRefusal as Refusal, ReadPromptPart, ReadPromptPartReply as Part,
    RemoteOutputUnavailable,
};
use collaboration_protocol::{
    ProviderOperationEffect, ProviderOperationKind, ProviderOperationStage,
};
use switchboard_session_store_contracts::ProviderOperationRecord;
use workspace_ids::CentralSessionId;

pub trait RemoteReplyLogPort: Send + Sync {
    fn locate<'a>(
        &'a self,
        target: &'a SessionRef,
        input: &'a str,
    ) -> RuntimeFuture<'a, Option<(uuid::Uuid, String)>>;
    fn read<'a>(
        &'a self,
        target: &'a SessionRef,
        history: uuid::Uuid,
        turn: &'a str,
    ) -> RuntimeFuture<'a, Option<String>>;
}

impl RemoteSessionRuntime {
    pub(crate) async fn saved_part(
        &self,
        registrar: &ProviderSessionRegistration,
        request: &ReadPromptPart,
    ) -> Part {
        let missing = Part::OutputUnavailable {
            reason: RemoteOutputUnavailable::NotRetained,
        };
        let Ok(operation) = OperationId::try_from(request.operation_id.as_str().to_owned()) else {
            return missing;
        };
        let mut store = registrar.store.lock().await;
        let Ok(Some(record)) = store.inspect(&operation).await else {
            return missing;
        };
        let Some(target) = record.target.as_ref() else {
            return missing;
        };
        // ReadPromptPart carries no target id. Require the session directory to resolve
        // the recorded id uniquely to the same service, endpoint and session.
        let Ok(id) = String::from(target.session_id.clone()).parse() else {
            return missing;
        };
        if store.session_target(&id).await.ok().flatten().as_ref() != Some(target) {
            return missing;
        }
        drop(store);
        match self
            .saved_answer(&record, &request.caller_central_session_id)
            .await
        {
            Ok(Some(Answer::Completed { text, .. })) => {
                TargetPrompts::text_part(&text, request.offset)
            }
            Err(reason) => Part::Refused { reason },
            _ => missing,
        }
    }
    pub(crate) async fn saved_answer(
        &self,
        record: &ProviderOperationRecord,
        caller: &CentralSessionId,
    ) -> Result<Option<Answer>, Refusal> {
        if record
            .caller_central_session_id
            .as_ref()
            .is_some_and(|saved| saved != caller)
        {
            return Err(Refusal::OperationConflict {});
        }
        if record.operation_kind != ProviderOperationKind::ConversationPrompt
            || record.stage != ProviderOperationStage::Terminal
            || record.effect != ProviderOperationEffect::Applied
            || record.caller_central_session_id.as_ref() != Some(caller)
        {
            return Ok(None);
        }
        let (Some(log), Some(target), Some(history), Some(turn), Some(stop)) = (
            &self.reply_log,
            &record.target,
            record.history_id,
            &record.turn_id,
            &record.terminal_stop_reason,
        ) else {
            return Ok(None);
        };
        let Some(text) = log.read(target, history, turn).await else {
            return Ok(None);
        };
        let stop_reason = if String::from(target.endpoint.endpoint_id.clone()) == "codex-local" {
            "completed".to_owned()
        } else {
            stop_label(stop.clone())
        };
        Ok(Some(Answer::Completed { text, stop_reason }))
    }
    pub(crate) async fn save_reply_location(
        &self,
        registrar: &ProviderSessionRegistration,
        target: &SessionRef,
        operation: &OperationId,
        caller: &CentralSessionId,
        input: &str,
        reply: &str,
    ) {
        let Some(log) = &self.reply_log else { return };
        let Some((history, turn)) = log.locate(target, input).await else {
            return;
        };
        if log.read(target, history, &turn).await.as_deref() != Some(reply) {
            return;
        }
        if registrar
            .store
            .lock()
            .await
            .bind_remote_prompt(operation, target, caller, Some((&turn, history)))
            .await
            .is_err()
        {
            tracing::warn!("remote reply location could not be saved");
        }
    }
}
