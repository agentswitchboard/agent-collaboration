use super::{
    ContentBlock, Dispatch, ExternalProviderRuntimeError, OwnTurnSignal, ProjectionBuffer,
    ProviderBehavior, ProviderItemProjection, SessionMessage, SessionNotification, SessionUpdate,
    StreamFact, decode_settings_update, is_known_update_kind, safe_update_kind,
};
/// What `update`, read while no turn runs, says about work the agent does by itself. A tool
/// call that this run already shows belongs to the turn that began it.
pub(super) fn own_turn_signal(
    update: &SessionMessage,
    behavior: &dyn ProviderBehavior,
    projection: &ProviderItemProjection,
) -> Option<OwnTurnSignal> {
    let SessionMessage::SessionMessage(Dispatch::Notification(notification)) = update else {
        return None;
    };
    if notification.method() != "session/update" {
        return None;
    }
    let update = notification.params().get("update")?;
    let known_tool = update
        .get("toolCallId")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|tool| projection.has_tool_item(tool));
    behavior
        .own_turn_signal(update)
        .filter(|signal| *signal != OwnTurnSignal::Works || !known_tool)
}

pub(super) struct ProjectedAgentText {
    pub(super) message_id: Option<String>,
    pub(super) text: String,
}

pub(super) fn project_update(
    update: SessionMessage,
    projection: &mut ProviderItemProjection,
    behavior: &dyn ProviderBehavior,
    buffer: &ProjectionBuffer,
    tool_in_current_turn: impl FnOnce(&str) -> bool,
    #[cfg(any(test, feature = "test-observation"))] observe_tool: impl FnOnce(&SessionUpdate),
) -> Result<Option<ProjectedAgentText>, ExternalProviderRuntimeError> {
    let SessionMessage::SessionMessage(dispatch) = update else {
        return Ok(None);
    };
    let Dispatch::Notification(notification) = &dispatch else {
        return Ok(None);
    };
    if notification.method() != "session/update" {
        return Ok(None);
    }
    let params = notification.params();
    let raw_update = params.get("update");
    let kind = raw_update
        .and_then(|raw| raw.get("sessionUpdate"))
        .and_then(serde_json::Value::as_str);
    if kind == Some("router_conversation_reset") {
        if let Some(id) = raw_update
            .and_then(|update| update.get("newSessionId"))
            .and_then(serde_json::Value::as_str)
            .filter(|id| (1..=4096).contains(&id.len()) && !id.contains('\0'))
        {
            buffer.facts().push(StreamFact::ConversationReset(
                switchboard_harness_contracts::HarnessSessionId(id.to_owned()),
            ));
        } else {
            tracing::warn!("ignored invalid provider conversation reset");
        }
        return Ok(None);
    }
    if kind == Some("usage_update") {
        if let Err(crate::provider_item_projection::ItemProjectionError::SinkClosed) =
            projection.observe_usage(params)
        {
            return Err(ExternalProviderRuntimeError::SinkClosed);
        }
        return Ok(None);
    }
    if let Some(kind) = kind
        && !is_known_update_kind(kind)
    {
        let content = raw_update
            .and_then(|raw| raw.get("content"))
            .and_then(|raw| raw.get("text"))
            .and_then(serde_json::Value::as_str);
        projection
            .observe_unknown(safe_update_kind(kind).unwrap_or("unrecognized"), content)
            .map_err(|_| ExternalProviderRuntimeError::FrameDecodeFailure)?;
        return Ok(None);
    }
    let Ok(typed) = serde_json::from_value::<SessionNotification>(params.clone()) else {
        if crate::provider_update_kind::has_unknown_informational_value(&dispatch) {
            projection
                .observe_unknown(
                    kind.and_then(safe_update_kind).unwrap_or("unrecognized"),
                    None,
                )
                .map_err(|_| ExternalProviderRuntimeError::FrameDecodeFailure)?;
        }
        return Ok(None);
    };
    if let SessionUpdate::ToolCallUpdate(tool) = &typed.update {
        let id = tool.tool_call_id.0.as_ref();
        // A continuation without an exact current-turn claim can only
        // update an item this run's projection already retains.
        if !projection.has_tool_item(id) && !tool_in_current_turn(id) {
            return Ok(None);
        }
    }
    #[cfg(any(test, feature = "test-observation"))]
    observe_tool(&typed.update);
    if let Some(update) = decode_settings_update(&typed.update, behavior) {
        use super::ProviderSettingsUpdate;
        let update = match params
            .get(crate::provider_settings_ingress::FRAME)
            .and_then(serde_json::Value::as_u64)
        {
            Some(frame) => ProviderSettingsUpdate::Ordered {
                frame,
                update: Box::new(update),
            },
            None => update,
        };
        buffer.facts().push(StreamFact::Catalogue(update));
    }
    let text = match &typed.update {
        SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
            ContentBlock::Text(content) => Some(ProjectedAgentText {
                message_id: chunk
                    .message_id
                    .as_ref()
                    .map(|id| id.0.to_string())
                    .filter(|id| !id.is_empty()),
                text: content.text.clone(),
            }),
            _ => None,
        },
        _ => None,
    };
    if let Err(crate::provider_item_projection::ItemProjectionError::SinkClosed) =
        projection.observe(&typed.update, raw_update)
    {
        return Err(ExternalProviderRuntimeError::SinkClosed);
    }
    Ok(text)
}
