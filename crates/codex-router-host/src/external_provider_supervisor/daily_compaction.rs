//! Compaction on the enrolled Host with its real command adapter and an ACP peer.
use super::{
    Action, CommandResponse, Ending, PromptPart, PromptSettings, Scenario, SessionCommandPort,
    daily_driver_fixture::frames, faults::Case, run,
};
use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
use serde_json::json;
use std::{
    fmt,
    path::Path,
    sync::{Arc, Mutex},
};
use switchboard_session_log::{SessionLogEventPayload, TurnEndOutcome};
use switchboard_session_payloads::{AssistantBody, ItemBody, TurnId};
use tokio::net::UnixListener;
use tracing::{
    Event, Level, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use tracing_subscriber::{
    Layer, filter::LevelFilter, layer::Context, prelude::*, registry::LookupSpan,
};

const PROMPT: &str = "promptcanaryb84d";
const ANSWER: &str = "answercanaryd92c";

#[tokio::test]
async fn a_failed_compaction_turn_keeps_its_started_receipt() {
    Box::pin(run(Scenario::CompactFailure)).await
}

#[derive(Default)]
struct MessageFields(bool);
impl Visit for MessageFields {
    fn record_debug(&mut self, _: &Field, value: &dyn fmt::Debug) {
        let rendered = format!("{value:?}");
        self.0 |= rendered.contains(PROMPT) || rendered.contains(ANSWER);
    }
}

#[derive(Default)]
struct Observations {
    saw_trace: bool,
    violations: Vec<(Level, String)>,
}
#[derive(Clone, Default)]
struct MessageTrace(Arc<Mutex<Observations>>);

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for MessageTrace {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        self.inspect_fields(event.metadata(), |fields| event.record(fields));
    }

    fn on_new_span(&self, attrs: &Attributes<'_>, _: &Id, _: Context<'_, S>) {
        self.inspect_fields(attrs.metadata(), |fields| attrs.record(fields));
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let span = ctx.span(id).expect("recording fields on a registered span");
        self.inspect_fields(span.metadata(), |fields| values.record(fields));
    }
}

impl MessageTrace {
    fn inspect_fields(&self, metadata: &Metadata<'_>, record: impl FnOnce(&mut MessageFields)) {
        let mut fields = MessageFields::default();
        record(&mut fields);
        let target = metadata.target();
        let mut seen = self.0.lock().unwrap();
        seen.saw_trace |= *metadata.level() == Level::TRACE;
        if fields.0
            && target != "agent_client_protocol"
            && !target.starts_with("agent_client_protocol::")
        {
            seen.violations.push((*metadata.level(), target.to_owned()));
        }
    }
}

#[tokio::test]
async fn ordinary_prompt_then_compact_only_acp_may_trace_message_text() {
    let trace = MessageTrace::default();
    // Nextest isolates each case. Capture the worker threads as well as this task.
    tracing_subscriber::registry()
        .with(LevelFilter::TRACE)
        .with(trace.clone())
        .try_init()
        .unwrap();
    tracing::trace!("capture active");
    Box::pin(run(Scenario::PromptTrace)).await;
    let seen = trace.0.lock().unwrap();
    assert!(seen.saw_trace);
    assert!(seen.violations.is_empty(), "{:?}", seen.violations);
}

pub(super) fn script(setup: AcpFixtureScript, scenario: Scenario, path: &Path) -> AcpFixtureScript {
    if matches!(scenario, Scenario::CompactFailure) {
        return setup
            .expect_recorded_request(
                "compact",
                "session/prompt",
                json!({"sessionId":"main-session"}),
                path,
            )
            .wait_for_socket_signal(&path.with_extension("sock"))
            .respond_error("compact", -32603);
    }
    let prompt = |text: &str| {
        json!({
            "sessionId": "main-session",
            "prompt": [{"type": "text", "text": text}],
        })
    };
    let reply = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "main-session",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": ANSWER}
            }
        }
    });
    setup
        .expect_request("ordinary", "session/prompt", prompt(PROMPT))
        .send(reply)
        .respond("ordinary", json!({"stopReason": "end_turn"}))
        .expect_request("compact", "session/prompt", prompt("/compact"))
        .respond("compact", json!({"stopReason": "end_turn"}))
}

pub(super) async fn check(case: &Case<'_>, scenario: Scenario) {
    if matches!(scenario, Scenario::CompactFailure) {
        let socket = UnixListener::bind(case.path.with_extension("sock")).unwrap();
        return compact_failure(case, socket).await;
    }
    let Ending::Started { turn_id, .. } = case
        .send(Action::AutoPrompt {
            parts: vec![PromptPart::Text {
                text: PROMPT.into(),
            }],
            settings: PromptSettings::unchanged(),
        })
        .await
    else {
        panic!("prompt was not started")
    };
    wait_for_turn(case, &turn_id, true).await;
    let Ending::CompactionStarted { turn_id, .. } = case.send(Action::CompactSession).await else {
        panic!("compaction was not started")
    };
    wait_for_turn(case, &turn_id, false).await;
}

async fn wait_for_turn(case: &Case<'_>, turn: &TurnId, check_reply: bool) {
    for _ in 0..1000 {
        let saved = records(case).await;
        let complete = saved.iter().any(|row| {
            matches!(&row.record.payload,
                SessionLogEventPayload::TurnEnded { turn_id, outcome: TurnEndOutcome::Ended }
                    if turn_id == turn)
        });
        if complete {
            if check_reply {
                assert!(saved.iter().any(|row| {
                    let SessionLogEventPayload::ItemFinished { item } = &row.record.payload else {
                        return false;
                    };
                    matches!(&item.body,
                        ItemBody::Assistant { body: AssistantBody::Message { text }, .. }
                            if text.text() == ANSWER)
                }));
            }
            return;
        }
    }
    panic!("turn did not finish")
}

async fn records(case: &Case<'_>) -> Vec<switchboard_session_log::StoredSessionLogEvent> {
    let head = case.writer.head(case.key).await.unwrap().unwrap();
    case.writer
        .events_after(&head.history_id, 0, 256)
        .await
        .unwrap()
}

async fn compact_failure(case: &Case<'_>, socket: UnixListener) {
    let request = (case.command)(Action::CompactSession);
    let answer = case
        .service
        .submit_command(case.driver, request.clone())
        .await;
    let CommandResponse::Answered {
        ending: Ending::CompactionStarted { ref turn_id, .. },
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    drop(socket.accept().await.unwrap());
    assert_eq!(
        frames(case.path)[1]["params"]["prompt"][0]["text"],
        "/compact"
    );
    for _ in 0..1000 {
        if let Some(outcome) =
            records(case)
                .await
                .into_iter()
                .find_map(|event| match event.record.payload {
                    SessionLogEventPayload::TurnEnded {
                        turn_id: id,
                        outcome,
                    } if &id == turn_id => Some(outcome),
                    _ => None,
                })
        {
            assert_eq!(outcome, TurnEndOutcome::Lost);
            assert_eq!(
                case.service.submit_command(case.driver, request).await,
                answer
            );
            return;
        }
    }
    panic!("no end of compaction turn")
}
