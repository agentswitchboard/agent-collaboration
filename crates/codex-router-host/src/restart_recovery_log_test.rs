use super::{
    AcpFixtureScript, EXPECTED_PROMPT, ExternalProviderSupervisor, InterruptedInput, LoadRig,
    bounded, logged_supervisor, prepare_restart_evidence, record_running_turns,
    recording_supervisor, session_log_input, submit_interrupted,
};
use collaboration_protocol::ProviderBindingIdentity;
use collaboration_protocol::ProviderIdentity;
use serde_json::json;
use session_event_model::InputId;
use sqlx::Connection;
use std::sync::Arc;
use switchboard_session_events::{ProviderSessionEventHub, SessionLogKey, SessionLogWriter};
use switchboard_session_log::SessionLogEventPayload;
use switchboard_session_log::{SessionLogHistoryId, TurnEndOutcome};
use switchboard_session_payloads::{ItemBody, TurnId, UserBody};
use tokio_util::sync::CancellationToken;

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

pub(super) async fn start_held_turn(
    rig: &LoadRig,
    log: &Arc<SessionLogWriter>,
    origin: InterruptedInput,
    gate_sock: Option<&std::path::Path>,
) -> (
    Arc<ExternalProviderSupervisor>,
    SessionLogKey,
    SessionLogHistoryId,
    TurnId,
    InputId,
) {
    let supervisor = bounded(
        "load",
        recording_supervisor(rig, Arc::clone(log), origin, gate_sock),
    )
    .await;
    let key =
        session_log_input(&ProviderIdentity::session_to_board(&rig.target).unwrap()).session_key;
    let mut updates = log.subscribe_live(&key).unwrap();
    let input = InputId::generate();
    bounded(
        "input admission",
        submit_interrupted(rig, &supervisor, origin, input.clone()),
    )
    .await;
    let (history, turn) = loop {
        if let Some(saved) = log.turn_for_input(&key, input.as_str()).await.unwrap() {
            break saved;
        }
        bounded("durable turn start", updates.changes.recv())
            .await
            .unwrap();
    };
    let events = log.events_after(&history, 0, 100).await.unwrap();
    assert_eq!(
        events.last().unwrap().event_number,
        log.saved_head(&key)
            .await
            .unwrap()
            .unwrap()
            .newest_event_number
    );
    assert!(events.iter().any(|event| matches!(
        &event.record.payload,
        SessionLogEventPayload::TurnStarted { turn_id } if turn_id == &turn
    )));
    assert!(!events.iter().any(|event| matches!(
        event.record.payload.item().map(|item| &item.body),
        Some(ItemBody::User {
            body: UserBody::Message { .. }
        })
    )));
    let wire = rig.root.path().join("interrupted.jsonl");
    bounded("held ACP request", async {
        while !wire.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    (supervisor, key, history, turn, input)
}

pub(super) async fn assert_pending_turn(rig: &LoadRig, turn: &TurnId) {
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(rig.root.path().join("provider.sqlite"))
            .read_only(true),
    )
    .await
    .unwrap();
    let pending: Vec<String> = sqlx::query_scalar(
        "SELECT pending_restart_turn_id FROM provider_session_records WHERE pending_restart_turn_id IS NOT NULL",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(pending, [turn.as_str()]);
    db.close().await.unwrap();
}

#[tokio::test]
async fn pending_turn_requires_a_readable_log_but_not_a_saved_end() {
    let rig = LoadRig::with_recovery(false, true).await;
    let path = rig.root.path().join("log.sqlite");
    let (log, _task) = SessionLogWriter::open(&path, rig.clock.clone(), Default::default())
        .await
        .unwrap();
    let key =
        session_log_input(&ProviderIdentity::session_to_board(&rig.target).unwrap()).session_key;
    let turn: TurnId = "pending".parse().unwrap();
    for ready in [false, true] {
        rig.store
            .lock()
            .await
            .record_pending_restart_turn(&rig.target, turn.as_str(), None, 42)
            .await
            .unwrap();
        if ready {
            log.run_startup_recovery().await.unwrap();
            assert_eq!(log.turn_end_outcome(&key, &turn).await.unwrap(), None);
        } else {
            assert!(log.turn_end_outcome(&key, &turn).await.is_err());
        }
        let evidence =
            prepare_restart_evidence(rig.root.path(), &[], Some(&rig.store), Some(&log)).await;
        if ready {
            let evidence = evidence.unwrap();
            let [candidate] = evidence.turns_for_test() else {
                panic!("expected one pending turn")
            };
            assert_eq!(candidate.session, key);
            assert_eq!(candidate.turn_id, turn);
        } else {
            assert!(evidence.is_none());
        }
    }
    rig.supervisor.shutdown().await.unwrap();
    log.close_log(&CancellationToken::new()).await.unwrap();
}

#[tokio::test]
async fn graceful_restart_does_not_resume_a_turn_that_finished_during_shutdown() {
    let rig = LoadRig::with_recovery(false, true).await;
    let sockets = collaboration_central_tokio::test_support::socket_root().unwrap();
    let gate_sock = sockets.path().join("r");
    let gate = tokio::net::UnixListener::bind(&gate_sock).unwrap();
    let path = rig.root.path().join("log.sqlite");
    let (log, task) = SessionLogWriter::open(&path, rig.clock.clone(), Default::default())
        .await
        .unwrap();
    log.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let writer = tokio::spawn(task.run(stop.clone()));
    let (supervisor, key, history, turn, _) =
        start_held_turn(&rig, &log, InterruptedInput::Prompt, Some(&gate_sock)).await;
    let (reply, _) = bounded("held reply", gate.accept()).await.unwrap();
    record_running_turns(&supervisor, &rig.store).await;
    assert_pending_turn(&rig, &turn).await;

    // supervisor_builder.rs cancels binding.retirement before finish_agent_work.
    // Let the reply settle after the shutdown snapshot and before that cancellation.
    drop(reply);
    bounded("ACP terminal", super::wait_for_end(&supervisor, &rig)).await;
    bounded("supervisor shutdown", supervisor.shutdown())
        .await
        .unwrap();
    drop(supervisor);
    stop.cancel();
    bounded("writer shutdown", writer).await.unwrap();
    log.close_log(&CancellationToken::new()).await.unwrap();
    drop(log);

    let (reopened, _task) = SessionLogWriter::open(&path, rig.clock.clone(), Default::default())
        .await
        .unwrap();
    let report = reopened.run_startup_recovery().await.unwrap();
    assert!(report.closed_turns.is_empty());
    let events = reopened.events_after(&history, 0, 100).await.unwrap();
    assert!(events.iter().any(|event| matches!(
        &event.record.payload,
        SessionLogEventPayload::TurnEnded { turn_id, outcome: TurnEndOutcome::Ended } if turn_id == &turn
    )), "{events:?}");
    assert_eq!(
        reopened.turn_end_outcome(&key, &turn).await.unwrap(),
        Some(TurnEndOutcome::Ended)
    );
    let evidence = prepare_restart_evidence(
        rig.root.path(),
        &report.closed_turns,
        Some(&rig.store),
        Some(&reopened),
    )
    .await;
    assert!(evidence.is_none(), "finished turn selected for recovery");
    assert!(
        rig.store
            .lock()
            .await
            .take_pending_restart_turns()
            .await
            .unwrap()
            .is_empty()
    );
    assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
    rig.supervisor.shutdown().await.unwrap();
    assert!(!rig.root.path().join("wire.jsonl").exists());
    reopened.close_log(&CancellationToken::new()).await.unwrap();
}
