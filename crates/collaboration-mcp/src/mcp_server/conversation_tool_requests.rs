//! MCP request wrappers add a bounded wait to the common conversation inputs.
use collaboration_client::{
    ConversationClientError, ConversationCreateInput, ConversationCreatePromptInput,
    ConversationLoadInput, ConversationPromptInput,
};
use collaboration_protocol::{PositiveSeconds, WorkspaceId};
use serde::Deserialize;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConversationCreateToolRequest {
    #[serde(flatten)]
    pub(super) create: ConversationCreateInput,
    #[serde(default)]
    pub(super) target_machine_id: Option<String>,
    #[serde(default)]
    pub(super) workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}

/// Why a cross-Mac create naming a full-access approval is refused before dispatch.
pub(super) const REMOTE_FULL_ACCESS_REFUSAL: &str =
    "fullAccessApprovalId is not supported on cross-Mac remote session creation";

impl ConversationCreateToolRequest {
    /// A cross-Mac create never carries a full-access approval (D119, P1): the
    /// approval names one of this Mac's endpoints and create operations, and only
    /// this Mac's own provider create uses it at Central.
    pub(super) fn remote_input_refusal(&self) -> Result<(), ConversationClientError> {
        if self.target_machine_id.is_some() && self.create.full_access_approval_id.is_some() {
            return Err(ConversationClientError::InvalidInput(
                REMOTE_FULL_ACCESS_REFUSAL,
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConversationLoadToolRequest {
    #[serde(flatten)]
    pub(super) load: ConversationLoadInput,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConversationPromptToolRequest {
    #[serde(flatten)]
    pub(super) address: TargetInput,
    pub(super) operation_id: Option<collaboration_protocol::OperationId>,
    pub(super) requested_by: collaboration_client::ConversationActor,
    pub(super) approver: Option<collaboration_protocol::ProviderIdentity>,
    pub(super) working_directory: Option<std::path::PathBuf>,
    pub(super) generation: Option<collaboration_protocol::CodexGeneration>,
    pub(super) message: collaboration_client::PublicPromptContent,
    pub(super) effort: Option<String>,
    #[serde(default)]
    pub(super) delivery: collaboration_protocol::MessageDelivery,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConversationCreatePromptToolRequest {
    #[serde(flatten)]
    pub(super) input: ConversationCreatePromptInput,
    #[serde(default)]
    pub(super) target_machine_id: Option<workspace_ids::MachineId>,
    #[serde(default)]
    pub(super) workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct TargetInput {
    pub(super) target: Option<collaboration_protocol::SessionRef>,
    pub(super) target_machine_id: Option<workspace_ids::MachineId>,
    pub(super) target_session_id: Option<workspace_ids::SessionId>,
}

pub(super) enum ToolTarget {
    Local(collaboration_protocol::SessionRef),
    Remote(workspace_ids::SessionRef),
}
impl TargetInput {
    pub(super) fn resolve(&self) -> Result<ToolTarget, &'static str> {
        let Some(machine_id) = self.target_machine_id.clone() else {
            if self.target_session_id.is_some() {
                return Err("targetSessionId requires targetMachineId");
            }
            return self
                .target
                .clone()
                .map(ToolTarget::Local)
                .ok_or("local conversations require target");
        };
        let nested = self
            .target
            .as_ref()
            .map(|t| String::from(t.session_id.clone()).parse::<workspace_ids::SessionId>())
            .transpose()
            .map_err(|_| "invalid remote session ID")?;
        if let (Some(a), Some(b)) = (&self.target_session_id, &nested)
            && a != b
        {
            return Err("targetSessionId conflicts with target.sessionId");
        }
        let session_id = self
            .target_session_id
            .clone()
            .or(nested)
            .ok_or("supply targetSessionId or target.sessionId")?;
        Ok(ToolTarget::Remote(workspace_ids::SessionRef {
            machine_id,
            session_id,
        }))
    }
}

impl ConversationPromptToolRequest {
    pub(super) fn local(
        self,
        target: collaboration_protocol::SessionRef,
    ) -> ConversationPromptInput {
        ConversationPromptInput {
            target,
            operation_id: self.operation_id,
            requested_by: self.requested_by,
            approver: self.approver,
            working_directory: self.working_directory,
            effort: self.effort,
            generation: self.generation,
            message: self.message,
            delivery: self.delivery,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SessionControlInput {
    #[serde(flatten)]
    pub(super) address: TargetInput,
    pub(super) operation_id: collaboration_protocol::OperationId,
    pub(super) generation: Option<collaboration_protocol::CodexGeneration>,
    pub(super) requested_by: collaboration_protocol::ProviderIdentity,
    pub(super) approver: collaboration_protocol::ProviderIdentity,
}

#[cfg(test)]
#[path = "remote_session_address_test.rs"]
mod tests;
