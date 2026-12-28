//! Native half of an admitted in-process session/new, shared by fresh starts and forks.
use crate::{
    AcpSchemaCatalog, AcpSessionBinding, ConversationOperationRecorder, ScratchScopeRegister,
    SessionSetupError, SessionSetupInputs, UnmaterializedBindingStore,
};
use codex_native_integration::{NativePayloadSchemas, NativeProtocolConnection};
use collaboration_protocol::{
    AdapterOperationFailure, CodexGeneration, ConversationCreateOutcome, EndpointRef,
    OperationEffect, OperationFailureKind, OperationId, SessionRef,
};
use serde_json::{Map, Value};
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
#[path = "managed_codex_launch_test.rs"]
mod tests;

pub struct ManagedCodexLaunch {
    pub actor_policy: crate::CreateActorPolicy,
    pub backend_path: PathBuf,
    pub generation: CodexGeneration,
    pub retirement: CancellationToken,
    pub schemas: Arc<NativePayloadSchemas>,
    pub holder: Arc<dyn UnmaterializedBindingStore>,
    pub recorder: Arc<dyn ConversationOperationRecorder>,
    pub scratch_scopes: Arc<dyn ScratchScopeRegister>,
    pub operation: OperationId,
    pub endpoint: EndpointRef,
    /// More about the thread's servers than ACP can say, by name, in Codex's own form.
    pub server_settings: Map<String, Value>,
}

pub struct PendingCodexBinding {
    binding: AcpSessionBinding,
    target: SessionRef,
}

impl ManagedCodexLaunch {
    pub async fn launch(
        &self,
        params: Value,
    ) -> Result<(SessionRef, PendingCodexBinding), Box<AdapterOperationFailure>> {
        let stage = if params.pointer("/_meta/codexRouter/forkThreadId").is_some() {
            "fork"
        } else {
            "new"
        };
        crate::session_creation::validate_create_actors(
            &params,
            Some(&self.endpoint.service_id),
            self.actor_policy,
        )
        .map_err(|error| setup_failure(stage, error))?;
        self.recorder
            .admit_create(&self.operation, &self.generation)
            .await
            .map_err(|_| setup_failure(stage, SessionSetupError::Unavailable))?;
        let result = tokio::select! {
            biased;
            () = self.retirement.cancelled() => Err(SessionSetupError::OutcomeUnknown),
            result = self.create_binding(params) => result,
        };
        match result {
            Ok(pending) => Ok((pending.target.clone(), pending)),
            Err(error) => {
                let failure = setup_failure(stage, error);
                // The record says what the caller hears.
                let nothing_happened = failure.effect == OperationEffect::None;
                let _recorded = self
                    .recorder
                    .record_failure(&self.operation, nothing_happened)
                    .await;
                Err(failure)
            }
        }
    }

    async fn create_binding(
        &self,
        params: Value,
    ) -> Result<PendingCodexBinding, SessionSetupError> {
        let mut catalog =
            AcpSchemaCatalog::load().map_err(|_| SessionSetupError::SchemaUnavailable)?;
        let connection = NativeProtocolConnection::connect(&self.backend_path)
            .await
            .map_err(|_| SessionSetupError::Unavailable)?;
        let binding = AcpSessionBinding::create_with_server_settings(
            &mut catalog,
            SessionSetupInputs {
                actor_policy: self.actor_policy,
                connection,
                schemas: self.schemas.clone(),
                generation: self.generation.clone(),
                params,
                operation_id: Some(self.operation.clone()),
                recorder: self.recorder.clone(),
                scratch_scopes: self.scratch_scopes.clone(),
            },
            &self.server_settings,
        )
        .await?;
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: binding
                .session_id()
                .to_owned()
                .try_into()
                .map_err(|_| SessionSetupError::OutcomeUnknown)?,
        };
        Ok(PendingCodexBinding { binding, target })
    }

    pub async fn discard(&self) {
        let _recorded = self.recorder.record_failure(&self.operation, false).await;
    }

    pub async fn activate(
        self,
        pending: PendingCodexBinding,
    ) -> Result<ConversationCreateOutcome, Box<AdapterOperationFailure>> {
        let PendingCodexBinding {
            mut binding,
            target,
        } = pending;
        let unknown = || setup_failure("settlement", SessionSetupError::OutcomeUnknown);
        let mode = binding.permission_mode_report().ok_or_else(unknown)?;
        if self.retirement.is_cancelled() {
            self.discard().await;
            return Err(unknown());
        }
        binding.admit(
            target.session_id.clone(),
            self.retirement,
            self.holder.session_presence().as_ref(),
        );
        let permission_differences = binding.permission_differences().to_vec();
        self.holder.hold(binding);
        self.recorder
            .record_created(&self.operation, &target.session_id, &mode)
            .await
            .map_err(|_| unknown())?;
        Ok(ConversationCreateOutcome::Created {
            operation_id: self.operation,
            target,
            permission_differences,
            effective_settings: Some(mode.effective_settings()),
        })
    }
}

fn setup_failure(stage: &str, error: SessionSetupError) -> Box<AdapterOperationFailure> {
    let frame = crate::acp_connection_dispatch::setup_error(Value::Null, &error);
    Box::new(AdapterOperationFailure {
        kind: match error {
            SessionSetupError::OutcomeUnknown
            | SessionSetupError::Unavailable
            | SessionSetupError::ToolServersUnavailable { .. }
            | SessionSetupError::SchemaUnavailable => OperationFailureKind::Unavailable,
            SessionSetupError::InvalidParameters => OperationFailureKind::ProtocolViolation,
            _ => OperationFailureKind::Rejected,
        },
        stage: stage.to_owned(),
        effect: match error {
            SessionSetupError::InvalidParameters
            | SessionSetupError::SchemaUnavailable
            | SessionSetupError::NativeRejected
            | SessionSetupError::ToolServersUnavailable { .. }
            | SessionSetupError::HostLocationsUnavailable { .. } => OperationEffect::None,
            _ => OperationEffect::Unknown,
        },
        service_kind: frame
            .pointer("/error/data/kind")
            .and_then(Value::as_str)
            .map(str::to_owned),
        message: error.to_string(),
        code: frame.pointer("/error/code").and_then(Value::as_i64),
        data: frame.pointer("/error/data").cloned(),
    })
}
