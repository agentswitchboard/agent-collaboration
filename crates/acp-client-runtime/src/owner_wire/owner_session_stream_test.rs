use super::{
    OwnTurnSignal, OwnerAcpWire, OwnerOpenedSession, OwnerStreamTarget, ProviderBehavior,
    SessionLifecycleFact, SessionObservation, SessionUpdates, StreamTurn, TransportRun, TurnId,
    TypedItemFact,
};
use crate::owner_wire::{
    AcpFrame, OwnerAcpOutput, ResponseKind,
    concurrent_prompt_turns::ConcurrentPromptTurns,
    output_stop_tests::{ReplyRecorder, inert_connection},
};
use crate::test_behavior::TestProviderBehavior;
use crate::{PreparedCompact, ProviderError, ProviderFacts, ProviderUpdate};
use agent_client_protocol::{Dispatch, UntypedMessage, schema::v1::SessionId};
use futures_util::FutureExt as _;
use provider_session_machines::{
    ModelReasoningMetadata, ProviderSettingKind, SessionGeneration,
    harness_lifecycle::{EventPort, EventRefusal, EventSendFuture},
    session_owner::{
        AuthorizationTarget, DispatchAuthorization, DispatchResult, OwnerIncarnation,
        PromptCompletion, TurnMembership, WireOutcome,
    },
};
use serde_json::{Value, json};
use session_event_model::{
    DraftItemBody, InputId, ItemFamily, PromptContent, ProviderSubmission, SourceItemKey,
    StopReason,
};
use std::{num::NonZeroUsize, sync::Arc};
use switchboard_harness_contracts::WorkReply;
use switchboard_session_payloads::AssistantBody;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const SESSION: &str = "stream-session";
const PREFIX: &str = "Patience is often treated as the passive cousin of effort, something we end";
const SUFFIX: &str = "ure while nothing seems to happen.\n\nFERTIG";

struct OwnTurnBehavior;

impl ProviderBehavior for OwnTurnBehavior {
    fn own_turn_signal(&self, update: &Value) -> Option<OwnTurnSignal> {
        (update["sessionUpdate"] == "agent_message_chunk").then_some(OwnTurnSignal::Works)
    }

    fn initialization_authentication(&self) -> crate::ProviderInitializationAuthentication {
        TestProviderBehavior.initialization_authentication()
    }

    fn can_reuse_setting_confirmation(&self, kind: ProviderSettingKind) -> bool {
        TestProviderBehavior.can_reuse_setting_confirmation(kind)
    }

    fn model_metadata_source(&self) -> crate::ModelMetadataSource {
        TestProviderBehavior.model_metadata_source()
    }

    fn decode_model_metadata(&self, value: &Value) -> ModelReasoningMetadata {
        TestProviderBehavior.decode_model_metadata(value)
    }

    fn auto_permission_mode(&self) -> crate::AutoPermissionMode {
        TestProviderBehavior.auto_permission_mode()
    }

    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        TestProviderBehavior.observe(update)
    }

    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        TestProviderBehavior.prepare(submission)
    }

    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        TestProviderBehavior.compact()
    }
}

struct StreamEvents(mpsc::UnboundedSender<SessionLifecycleFact>);

impl EventPort<SessionLifecycleFact> for StreamEvents {
    fn send<'a>(&'a self, fact: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async move { self.0.send(fact).map_err(|_| EventRefusal::Stopped) })
    }
}

fn message_chunk(id: &str, text: &str) -> Dispatch {
    Dispatch::Notification(
        UntypedMessage::new(
            "session/update",
            json!({
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "agent_message_chunk", "messageId": id,
                    "content": {"type": "text", "text": text}
                }
            }),
        )
        .expect("agent message notification"),
    )
}

#[test]
fn conversation_reset_only_projects_nonempty_nul_free_ids_up_to_4096_bytes() {
    let buffer = Arc::new(super::ProjectionBuffer::default());
    let mut projection = super::ProviderItemProjection::new(
        SESSION.to_owned(),
        buffer.clone(),
        Arc::new(TestProviderBehavior),
    );
    let limit = "é".repeat(2048);
    for (id, valid) in [
        ("a", true),
        (limit.as_str(), true),
        ("", false),
        ("a\0b", false),
        (&format!("{limit}b"), false),
    ] {
        let notification = UntypedMessage::new(
            "session/update",
            json!({
                "sessionId": SESSION,
                "update": {"sessionUpdate": "router_conversation_reset", "newSessionId": id}
            }),
        )
        .unwrap();
        super::project_update(
            super::SessionMessage::SessionMessage(Dispatch::Notification(notification)),
            &mut projection,
            &TestProviderBehavior,
            &buffer,
            |_| false,
            |_| {},
        )
        .unwrap();
        let facts = buffer.take();
        if valid {
            assert!(
                matches!(facts.as_slice(), [super::StreamFact::ConversationReset(reset)] if reset.0 == id)
            );
        } else {
            assert!(facts.is_empty());
        }
    }
}

fn flushed_message(
    events: &mut mpsc::UnboundedReceiver<SessionLifecycleFact>,
    expected_turn: Option<TurnId>,
    id: &str,
) -> String {
    let SessionLifecycleFact::StreamFlush {
        turn, observations, ..
    } = events.try_recv().expect("stream flush")
    else {
        panic!("expected the message flush");
    };
    assert_eq!(turn, StreamTurn::Observed(expected_turn));
    observations
        .into_iter()
        .find_map(|observation| match observation {
            SessionObservation::Item(TypedItemFact::Drafted {
                correlation,
                body: DraftItemBody::Assistant(AssistantBody::Message { text }),
            }) if correlation.family == ItemFamily::AgentMessage
                && correlation.source_key == SourceItemKey::AgentNamed(id.to_owned()) =>
            {
                Some(text.text().to_owned())
            }
            _ => None,
        })
        .expect("named assistant draft")
}

fn start_prompt(
    wire: &OwnerAcpWire,
    output: &mut OwnerAcpOutput,
    run: TransportRun,
    turn: TurnId,
) -> (ResponseKind, oneshot::Receiver<WorkReply>) {
    let authorization = DispatchAuthorization {
        incarnation: run.incarnation,
        run: run.generation,
        input_id: InputId::generate(),
        authorization_seq: 1,
        target: AuthorizationTarget::NewTurn,
    };
    wire.apply_membership(
        run.incarnation,
        TurnMembership::Provisional {
            run: run.generation,
            turn,
        },
    );
    let (reply, receipt) = oneshot::channel();
    wire.offer_work_prompt(
        authorization.clone(),
        turn,
        SESSION.to_owned(),
        Vec::new(),
        false,
        Box::new(ReplyRecorder(reply)),
    )
    .expect("offer prompted turn");
    assert_eq!(
        wire.take(&authorization),
        Ok(DispatchResult::Taken(authorization))
    );
    assert_eq!(wire.current_turn(run), Some(turn));
    let sent = output.output.try_recv().expect("prompt frame");
    let AcpFrame::Request { correlation, .. } = sent.frame else {
        panic!("expected prompt request");
    };
    (correlation, receipt)
}

#[tokio::test]
async fn yielding_own_turn_keeps_its_draft_and_stays_out_of_the_queued_reply() {
    let run = TransportRun {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        generation: SessionGeneration::from_number(1),
    };
    let session = OwnerOpenedSession {
        provider_id: SessionId::new(SESSION),
        connection: inert_connection().await,
        route: None,
        capabilities: Default::default(),
        catalog: Default::default(),
        behavior: Arc::new(OwnTurnBehavior),
        buffer: Arc::default(),
        projection: None,
        restore_notices: Vec::new(),
        provisional_permission: None,
        observed_tool_calls: Arc::default(),
        opening_disposal: None,
    };
    let (wire, mut output) = OwnerAcpWire::new(NonZeroUsize::MIN, session.behavior.clone());
    let wire = Arc::new(wire);
    wire.open_route(run, SESSION.to_owned());
    assert!(wire.activate_route(run));
    let retired = CancellationToken::new();
    let (events, mut facts) = mpsc::unbounded_channel();
    let target = OwnerStreamTarget::for_lifecycle(
        run,
        wire.clone(),
        retired.clone(),
        Arc::new(StreamEvents(events)),
    );
    let (send, updates) = mpsc::unbounded_channel();
    let mut reader =
        std::pin::pin!(session.read_updates(SessionUpdates::Restored(updates), target));

    // Drive the reader until it needs another input before changing wire membership.
    assert_eq!(wire.current_turn(run), None);
    send.send(message_chunk("msg_own", PREFIX)).unwrap();
    assert!(reader.as_mut().now_or_never().is_none());
    assert!(matches!(
        facts.try_recv(),
        Ok(SessionLifecycleFact::OwnTurnObserved { run: observed, .. }) if observed == run.generation
    ));
    assert_eq!(flushed_message(&mut facts, None, "msg_own"), PREFIX);

    let queued = TurnId(Uuid::now_v7());
    let after = TurnId(Uuid::now_v7());
    // Reuse the original ID after settlement so a stale exclusion would hide the reply.
    for (turn, id, answer) in [(queued, "msg_queued", "VIER"), (after, "msg_own", "FÜNF")] {
        let (prompt, mut receipt) = start_prompt(&wire, &mut output, run, turn);
        if turn == queued {
            send.send(message_chunk("msg_own", SUFFIX)).unwrap();
        }
        send.send(message_chunk(id, answer)).unwrap();
        prompt.complete(
            Some(Ok(json!({"stopReason": "end_turn"}))),
            false,
            &OwnTurnBehavior,
            &ConcurrentPromptTurns::default(),
        );
        assert!(reader.as_mut().now_or_never().is_none());
        let WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome:
                WireOutcome::Confirmed(PromptCompletion {
                    turn_usage: None,
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                    response,
                }),
            ..
        }) = receipt.try_recv().expect("settled prompt")
        else {
            panic!("expected a confirmed end_turn");
        };
        if turn == queued {
            let continued = flushed_message(&mut facts, Some(turn), "msg_own");
            assert_eq!(continued, format!("{PREFIX}{SUFFIX}"));
        }
        assert_eq!(response, answer);
        assert_eq!(flushed_message(&mut facts, Some(turn), id), answer);
        assert!(matches!(
            facts.try_recv(),
            Ok(SessionLifecycleFact::StreamFlush { turn: StreamTurn::Observed(Some(ended)), .. })
                if ended == turn
        ));
        wire.apply_membership(
            run.incarnation,
            TurnMembership::End {
                run: run.generation,
                turn,
            },
        );
    }
    retired.cancel();
    reader.await.expect("reader retired");
}
