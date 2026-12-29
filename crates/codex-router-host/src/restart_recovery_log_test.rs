use super::{AcpFixtureScript, EXPECTED_PROMPT, LoadRig, logged_supervisor};
use collaboration_protocol::ProviderBindingIdentity;
use serde_json::json;
use std::sync::Arc;
use switchboard_session_events::{ProviderSessionEventHub, SessionLogKey, SessionLogWriter};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_payloads::{ItemBody, TurnId, UserBody};

pub(super) async fn attach_recovery_provider(
    rig: &mut LoadRig,
    log: Arc<SessionLogWriter>,
    binding: ProviderBindingIdentity,
) -> Arc<ProviderSessionEventHub> {
    let id = json!({"sessionId": rig.target.session_id});
    let wire = rig.root.path().join("wire.jsonl");
    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond("init", json!({"protocolVersion":1,"agentCapabilities":{
            "loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}
        }}))
        .expect_recorded_request("load", "session/load", id.clone(), &wire)
        .respond("load", json!({}))
        .expect_recorded_request("prompt", "session/prompt", id, &wire)
        .respond("prompt", json!({"stopReason":"end_turn"}));
    let (supervisor, hub) = logged_supervisor(rig, log, script, binding).await;
    rig.supervisor = supervisor;
    hub
}

pub(super) async fn assert_saved_message(
    log: &SessionLogWriter,
    key: &SessionLogKey,
    interrupted: &TurnId,
) {
    let head = log.saved_head(key).await.unwrap().unwrap();
    let events = log.events_after(&head.history_id, 0, 100).await.unwrap();
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| {
            if let SessionLogEventPayload::ItemFinished { item } = &event.record.payload
                && matches!(
                    &item.body,
                    ItemBody::User {
                        body: UserBody::Message { .. }
                    }
                )
            {
                Some(item)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(messages.len(), 1, "{events:?}");
    let message = messages[0];
    assert!(matches!(&message.body, ItemBody::User {
        body: UserBody::Message { text, sender, display_alias: Some(alias), body_ref: None }
    } if text.text() == EXPECTED_PROMPT && sender == "router-recovery" && alias == "Router"));
    let resumed = message.turn.as_ref().unwrap();
    assert_ne!(resumed, interrupted);
    assert!(events.iter().any(|event| matches!(&event.record.payload, SessionLogEventPayload::TurnStarted { turn_id } if turn_id == resumed)));
    let saved = log
        .item_as_of(
            &head.history_id,
            message.id.as_str(),
            head.newest_event_number,
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&saved.item, message);
}
