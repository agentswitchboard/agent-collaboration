//! Calls the local Router with a remote session address and the caller's own identity.
use super::{ClientError, CollaborationClient};
use collaboration_protocol::{
    McpEndpoint, OperationId, SessionRef,
    remote_sessions::{
        ListWorkspaceSessionsReply, RemoteControlResult, RemotePromptInput, RemotePromptResult,
        RemoteSessionAction, SessionRef as Address, WorkspaceSessionsInput,
    },
};
use serde_json::json;
use std::time::Duration;

impl CollaborationClient {
    pub async fn workspace_sessions_list(
        &self,
        input: &WorkspaceSessionsInput,
    ) -> Result<ListWorkspaceSessionsReply, ClientError> {
        let data = self
            .session_call("workspace_sessions_list", json!(input))
            .await?;
        serde_json::from_value(data)
            .map_err(|_| ClientError::Protocol("invalid workspace session page"))
    }
    pub async fn control_on_machine(
        &self,
        action: RemoteSessionAction,
        target: &Address,
        operation_id: &OperationId,
        caller: &SessionRef,
    ) -> Result<RemoteControlResult, ClientError> {
        let name = match action {
            RemoteSessionAction::Close => "conversation_close",
            RemoteSessionAction::Reopen => "conversation_reopen",
        };
        let result = self
            .session_call(
                name,
                json!({"targetMachineId":target.machine_id,"targetSessionId":target.session_id,
            "requestedBy":caller,"approver":caller,"operationId":operation_id}),
            )
            .await?;
        let decoded: RemoteControlResult = serde_json::from_value(result)
            .map_err(|_| ClientError::Protocol("invalid remote control result"))?;
        let RemoteControlResult::RemoteSaved { target: actual, .. } = &decoded;
        if target != actual {
            return Err(ClientError::Protocol("control target mismatch"));
        }
        Ok(decoded)
    }
    pub async fn prompt_on_machine(
        &self,
        input: &RemotePromptInput,
        caller: &SessionRef,
        timeout: Duration,
    ) -> Result<RemotePromptResult, ClientError> {
        let result=self.connection.call_with_timeout(McpEndpoint::Session,"conversation_prompt",json!({
            "targetMachineId":input.target.machine_id,"targetSessionId":input.target.session_id,
            "operationId":input.operation_id,"requestedBy":caller,"message":{"kind":"humanUser","text":input.text},
            "effort":input.effort,"delivery":input.delivery,"timeoutSeconds":timeout.as_secs()
        }),timeout.saturating_add(Duration::from_secs(30))).await?;
        let decoded = serde_json::from_value(result)
            .map_err(|_| ClientError::Protocol("invalid remote prompt result"))?;
        let (target, id) = match &decoded {
            RemotePromptResult::RemoteCompleted {
                target,
                operation_id,
                ..
            }
            | RemotePromptResult::RemoteSteered {
                target,
                operation_id,
                ..
            }
            | RemotePromptResult::RemotePending {
                target,
                operation_id,
            } => (target, operation_id),
        };
        if target != &input.target || id != &input.operation_id {
            return Err(ClientError::Protocol("prompt operation or target mismatch"));
        }
        Ok(decoded)
    }
}
