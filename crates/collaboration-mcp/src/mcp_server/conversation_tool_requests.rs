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
    pub(super) prompt: ConversationPromptInput,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConversationCreatePromptToolRequest {
    #[serde(flatten)]
    pub(super) input: ConversationCreatePromptInput,
    #[serde(default)]
    pub(super) workspace_id: Option<WorkspaceId>,
    #[serde(default)]
    pub(super) timeout_seconds: Option<PositiveSeconds>,
}
