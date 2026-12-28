//! Decode load replay without publishing any part of it early.

use crate::provider_item_projection::{ItemProjectionError, ProviderItemProjection};
use crate::provider_settings_catalog_codec::apply_settings_update;
use crate::provider_update_kind::{is_known_update_kind, safe_update_kind};
use crate::{ExternalProviderRuntimeError, SessionEventSink};
use agent_client_protocol::{
    Dispatch,
    schema::v1::{SessionNotification, SessionUpdate},
};
use session_event_model::{InputId, SessionEvent, StopReason, TurnOutcome};
use std::{num::NonZeroUsize, sync::Arc};
use switchboard_harness_contracts::ReplayCompleteness;

pub(crate) fn replay_queued_session_updates(
    session_id: String,
    updates: &mut tokio::sync::mpsc::UnboundedReceiver<Dispatch>,
    event_sink: Arc<dyn SessionEventSink>,
    behavior: Arc<dyn crate::ProviderBehavior>,
    settings_catalog: &mut provider_session_machines::ProviderSettingsCatalog,
) -> Result<(ProviderItemProjection, ReplayCompleteness), ExternalProviderRuntimeError> {
    let mut projection = ProviderItemProjection::new(
        session_id.clone(),
        Arc::clone(&event_sink),
        Arc::clone(&behavior),
    );
    projection.admit().map_err(replay_projection_error)?;
    let mut historical_turn: Option<String> = None;
    let mut saw_agent_output = false;
    let mut skipped_updates = 0;
    while let Ok(update) = updates.try_recv() {
        let Dispatch::Notification(notification) = update else {
            continue;
        };
        if notification.method() != "session/update" {
            continue;
        }
        let params = notification.params();
        let kind = params
            .get("update")
            .and_then(|update| update.get("sessionUpdate"))
            .and_then(serde_json::Value::as_str);
        if kind == Some("usage_update") {
            projection
                .observe_usage(params)
                .map_err(replay_projection_error)?;
            continue;
        }
        if let Some(kind) = kind
            && !is_known_update_kind(kind)
        {
            let source_kind = safe_update_kind(kind).unwrap_or("unrecognized");
            let content = params
                .get("update")
                .and_then(|update| update.get("content"))
                .and_then(|content| content.get("text"))
                .and_then(serde_json::Value::as_str);
            projection
                .observe_unknown(source_kind, content)
                .map_err(replay_projection_error)?;
            continue;
        }
        let Ok(notification) = serde_json::from_value::<SessionNotification>(params.clone()) else {
            skipped_updates += 1;
            tracing::warn!("malformed ACP replay update");
            continue;
        };
        apply_settings_update(settings_catalog, &notification.update, behavior.as_ref());
        match replayed_update_role(&notification.update) {
            ReplayedUpdateRole::UserInput if historical_turn.is_none() || saw_agent_output => {
                end_historical_turn(
                    &mut historical_turn,
                    &mut projection,
                    &event_sink,
                    &session_id,
                )?;
                let turn_id = uuid::Uuid::now_v7().to_string();
                event_sink
                    .publish(
                        &session_id,
                        SessionEvent::TurnStarted {
                            turn_id: turn_id.clone(),
                            input_id: InputId::generate(),
                        },
                    )
                    .map_err(|_| ExternalProviderRuntimeError::SinkClosed)?;
                historical_turn = Some(turn_id);
                saw_agent_output = false;
            }
            ReplayedUpdateRole::AgentOutput => saw_agent_output = true,
            ReplayedUpdateRole::UserInput | ReplayedUpdateRole::SessionMetadata => {}
        }
        projection
            .observe(&notification.update, params.get("update"))
            .map_err(replay_projection_error)?;
    }
    end_historical_turn(
        &mut historical_turn,
        &mut projection,
        &event_sink,
        &session_id,
    )?;
    let completeness = NonZeroUsize::new(skipped_updates)
        .map_or(ReplayCompleteness::Complete, |skipped_updates| {
            ReplayCompleteness::Incomplete { skipped_updates }
        });
    Ok((projection, completeness))
}

/// What a replayed update is to the turn it arrives in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReplayedUpdateRole {
    /// The user's message; after the agent's output it starts the next turn.
    UserInput,
    /// The agent answering the user's input: once seen, the next user message is a new turn.
    AgentOutput,
    /// The session's mode, commands, options, details or usage changed. It can arrive at
    /// any point, between two chunks of one user message too, and ends no one's input.
    SessionMetadata,
}

fn replayed_update_role(update: &SessionUpdate) -> ReplayedUpdateRole {
    match update {
        SessionUpdate::UserMessageChunk(_) => ReplayedUpdateRole::UserInput,
        SessionUpdate::AvailableCommandsUpdate(_)
        | SessionUpdate::CurrentModeUpdate(_)
        | SessionUpdate::ConfigOptionUpdate(_)
        | SessionUpdate::SessionInfoUpdate(_)
        | SessionUpdate::UsageUpdate(_) => ReplayedUpdateRole::SessionMetadata,
        // Message and thought chunks, tool calls and their updates, plans, and any kind
        // this build does not name: the agent's own output, as before.
        _ => ReplayedUpdateRole::AgentOutput,
    }
}

fn end_historical_turn(
    turn_id: &mut Option<String>,
    projection: &mut ProviderItemProjection,
    event_sink: &Arc<dyn SessionEventSink>,
    session_id: &str,
) -> Result<(), ExternalProviderRuntimeError> {
    projection.finish().map_err(replay_projection_error)?;
    if let Some(turn_id) = turn_id.take() {
        event_sink
            .publish(
                session_id,
                SessionEvent::TurnEnded {
                    turn_id,
                    outcome: TurnOutcome::Ended {
                        stop_reason: StopReason::Unknown("replayed".to_owned()),
                        local_cause: None,
                    },
                },
            )
            .map_err(|_| ExternalProviderRuntimeError::SinkClosed)?;
    }
    Ok(())
}

fn replay_projection_error(error: ItemProjectionError) -> ExternalProviderRuntimeError {
    match error {
        ItemProjectionError::OutputLimit => ExternalProviderRuntimeError::HistoryReplayUnavailable,
        ItemProjectionError::SinkClosed => ExternalProviderRuntimeError::SinkClosed,
    }
}

#[cfg(test)]
#[path = "owner_session_replay_test.rs"]
mod tests;
