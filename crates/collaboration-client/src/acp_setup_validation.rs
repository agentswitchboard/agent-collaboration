use super::{
    ClientError, ConversationCreateRequest, ConversationEnd, ConversationOutputUnavailableReason,
    EndpointRef, Path, ProviderPromptOutput, ProviderPromptStopReason, PublicPromptContent, Value,
    json,
};
use serde::Deserialize as _;
pub(crate) fn prompt_stop_reason(result: &Value) -> Result<ProviderPromptStopReason, ClientError> {
    let reason = result
        .get("stopReason")
        .ok_or(ClientError::Protocol("missing ACP prompt stop reason"))?;
    ProviderPromptStopReason::deserialize(reason)
        .map_err(|_| ClientError::Protocol("invalid ACP prompt stop reason"))
}

pub(super) fn prompt_end(result: &Value) -> Result<ConversationEnd, ClientError> {
    Ok(match prompt_stop_reason(result)? {
        ProviderPromptStopReason::Cancelled => ConversationEnd::Cancelled,
        _ => ConversationEnd::Completed,
    })
}

pub(super) fn conversation_prompt_text(message: &PublicPromptContent) -> &str {
    match message {
        PublicPromptContent::Agent { text, .. } | PublicPromptContent::HumanUser { text } => {
            text.as_str()
        }
    }
}

pub(super) fn codex_final_reply_output(
    result: &Value,
) -> Result<ProviderPromptOutput, ClientError> {
    let final_reply = result
        .get("_meta")
        .and_then(Value::as_object)
        .and_then(|metadata| metadata.get("codex-router/finalReply"));
    let Some(final_reply) = final_reply else {
        return Ok(unavailable_codex_output());
    };
    serde_json::from_value(final_reply.clone())
        .map_err(|_| ClientError::Protocol("invalid Codex final reply metadata"))
}

pub(super) fn unavailable_codex_output() -> ProviderPromptOutput {
    ProviderPromptOutput::Unavailable {
        reason: ConversationOutputUnavailableReason::NotRetained,
    }
}

pub(super) fn validate_conversation_endpoint(
    observed: &EndpointRef,
    requested: &EndpointRef,
) -> Result<(), ClientError> {
    if observed != requested {
        return Err(ClientError::InvalidRequest(
            "conversation endpoint belongs to another service",
        ));
    }
    Ok(())
}

pub(super) fn validate_conversation_create_request(
    request: &ConversationCreateRequest,
) -> Result<(), ClientError> {
    if !request.cwd.is_absolute() {
        return Err(ClientError::InvalidRequest("ACP cwd must be absolute"));
    }
    if request.session.is_some() && request.fork.is_some() {
        return Err(ClientError::InvalidRequest(
            "session and fork cannot be selected together",
        ));
    }
    if request.session.is_some()
        && (request.model.is_some()
            || request.access.is_some()
            || request.created_by.is_some()
            || request.approver.is_some()
            || request.root_message_id.is_some())
    {
        return Err(ClientError::InvalidRequest(
            "existing session cannot change creation settings",
        ));
    }
    if request.session.is_none()
        && request.fork.is_none()
        && (request.model.is_none() || request.effort.is_none() || request.access.is_none())
    {
        return Err(ClientError::InvalidRequest(
            "new conversation requires model, effort, and access",
        ));
    }
    if request.session.is_none() {
        let created_by = request
            .created_by
            .as_ref()
            .ok_or(ClientError::InvalidRequest(
                "new or forked conversation requires createdBy",
            ))?;
        let approver = request
            .approver
            .as_ref()
            .ok_or(ClientError::InvalidRequest(
                "new or forked conversation requires approver",
            ))?;
        if created_by.endpoint.service_id != request.endpoint.service_id
            || approver.endpoint.service_id != request.endpoint.service_id
        {
            return Err(ClientError::InvalidRequest(
                "conversation identities belong to another service",
            ));
        }
    }
    Ok(())
}

/// Creates the session's scratch folder if needed and records this use, holding
/// the scope's lock shared so the Host's scratch sweep never removes it midway.
pub(super) async fn prepare_session_scratch(path: &Path) -> Result<(), ClientError> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || codex_native_integration::prepare_scratch_scope(&path))
        .await
        .map_err(|_| ClientError::Protocol("scratch preparation did not complete"))??;
    Ok(())
}

/// Creates the project directories write-restricted access declares writable.
///
/// Workspace-write already owns the worktree, so Router must not materialize
/// `tmp/` or `docs/wip/` in it on that path.
pub(super) fn prepare_project_write_areas(cwd: &Path, access: Option<&str>) -> std::io::Result<()> {
    if access != Some("write-restricted") {
        return Ok(());
    }
    std::fs::create_dir_all(cwd.join("tmp"))?;
    std::fs::create_dir_all(cwd.join("docs/wip"))
}

/// Omits the effort key entirely when the caller selected none, so the adapter
/// reads absence rather than a null it would have to interpret.
pub(super) fn router_metadata_effort(effort: Option<&str>) -> Value {
    effort.map_or_else(|| json!({}), |effort| json!({"effort": effort}))
}

pub(super) fn session_scratch_scope() -> String {
    format!("session-{}", uuid::Uuid::now_v7())
}
