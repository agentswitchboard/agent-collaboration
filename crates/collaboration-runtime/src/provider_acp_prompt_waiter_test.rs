use super::*;
use codex_acp_adapter::bounded_acp_output;
use router_clock::ManualClock;
use std::{num::NonZeroUsize, time::Duration};

use switchboard_session_events::owner_inbox::{
    HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
    HubPublicationRefusal, HubPublicationStamp, HubSessionInbox,
};
use switchboard_session_store::ProviderOperationStore;
use uuid::Uuid;

const TURN: &str = "held-turn";

fn commit(incarnation: Uuid, sequence: u64, event: SessionEvent) -> HubPublication {
    HubPublication::Commit {
        stamp: HubPublicationStamp {
            incarnation,
            sequence,
        },
        facts: vec![HubPublicationFact::Event(event)],
        observed_at_seconds: 0,
    }
}

fn rebase(incarnation: Uuid, sequence: u64, state: SessionState) -> HubPublication {
    HubPublication::Rebase {
        stamp: HubPublicationStamp {
            incarnation,
            sequence,
        },
        baseline: Box::new(HubPublicationBaseline {
            turn_running: state == SessionState::Running,
            active_turn_id: None,
            state,
            capabilities: Some(CapabilityReport::default()),
            settings: None,
            skills: session_event_model::SkillView::Unknown,
            history: HubHistoryAvailability::Unavailable,
        }),
    }
}

async fn apply(inbox: &HubSessionInbox, publication: HubPublication) {
    inbox
        .try_offer(publication)
        .expect("enqueue batch")
        .await
        .expect("batch receipt")
        .expect("apply batch");
}

fn terminal() -> SessionEvent {
    ended(TURN, StopReason::MaxTokens)
}

fn ended(turn: &str, stop_reason: StopReason) -> SessionEvent {
    SessionEvent::TurnEnded {
        turn_id: turn.to_owned(),
        outcome: TurnOutcome::Ended {
            stop_reason,
            local_cause: None,
        },
    }
}

async fn busy_prompt_rebase_reply(
    state: SessionState,
    retained: Option<StopReason>,
    later: &[SessionEvent],
) -> Value {
    busy_prompt_rebase_reply_with_history(state, retained, later, ReattachHistory::Available).await
}

enum ReattachHistory {
    Available,
    HeldThroughDeadline,
}

async fn busy_prompt_rebase_reply_with_history(
    state: SessionState,
    retained: Option<StopReason>,
    later: &[SessionEvent],
    history: ReattachHistory,
) -> Value {
    let root = tempfile::tempdir().expect("private root");
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    // The retained-terminal case loses the marker to receiver lag. The other
    // case receives the marker from its original attachment.
    let subscriber_capacity = if retained.is_some() { 1 } else { 256 };
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (hub, joined) = collaboration_service::provider_hub_fixture(
        Arc::new(tokio::sync::Mutex::new(store)),
        clock.clone(),
        subscriber_capacity,
    );
    let session: SessionRef = serde_json::from_value(json!({
        "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "cursor-local"},
        "sessionId": Uuid::now_v7(),
    }))
    .expect("session");
    let incarnation = Uuid::now_v7();
    let stop = CancellationToken::new();
    let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
    inbox
        .install_incarnation(None, incarnation)
        .expect("install owner");
    let worker = tokio::spawn(worker.expect("inbox worker").run(stop.clone()));
    apply(&inbox, rebase(incarnation, 1, SessionState::Idle)).await;
    let (output, mut replies) = bounded_acp_output(stop.clone());
    let mut observers = ProviderSessionObservers::new(joined.clone(), output.clone(), false);
    observers
        .attach(session.clone(), false, false)
        .await
        .expect("connection observer");
    apply(
        &inbox,
        commit(
            incarnation,
            2,
            SessionEvent::TurnStarted {
                turn_id: TURN.to_owned(),
                input_id: session_event_model::InputId::generate(),
            },
        ),
    )
    .await;
    let attachment = joined
        .attach(session.clone())
        .await
        .expect("busy prompt subscription");
    let observed = observers
        .observed_events
        .get(&session)
        .expect("connection observer")
        .clone();
    let mut waiter = std::pin::pin!(stream_prompt(PromptEventStream {
        output,
        id: json!(4),
        turn_id: TURN.to_owned(),
        events: joined.as_ref(),
        clock: clock.as_ref(),
        session: session.clone(),
        attachment,
        observed,
    }));
    assert!(
        futures_util::poll!(&mut waiter).is_pending(),
        "busy prompt waits on its turn"
    );

    let held = hub.hold_history_for_test(session.clone()).await;
    let buffered = inbox
        .try_offer(commit(
            incarnation,
            3,
            SessionEvent::StateChanged {
                state: SessionState::Running,
            },
        ))
        .expect("fill the one-slot inbox while history is held");
    assert!(matches!(
        inbox.try_offer(commit(incarnation, 4, terminal())),
        Err(HubPublicationRefusal::Full)
    ));
    drop(held);
    buffered
        .await
        .expect("buffered receipt")
        .expect("buffered batch applied");
    apply(&inbox, rebase(incarnation, 5, state)).await;
    if let Some(reason) = retained {
        apply(&inbox, commit(incarnation, 6, ended(TURN, reason))).await;
    }
    if !later.is_empty() {
        assert!(
            futures_util::poll!(&mut waiter).is_pending(),
            "the waiter must stay pending on the rebased running turn"
        );
        for (sequence, event) in (6..).zip(later.iter().cloned()) {
            apply(&inbox, commit(incarnation, sequence, event)).await;
        }
    }

    match history {
        ReattachHistory::Available => waiter.await,
        ReattachHistory::HeldThroughDeadline => {
            let held = hub.hold_history_for_test(session.clone()).await;
            assert!(
                futures_util::poll!(&mut waiter).is_pending(),
                "the lagged prompt waits for the held history"
            );
            clock.advance(Duration::from_secs(10)).expect("reach L");
            assert!(
                futures_util::poll!(&mut waiter).is_ready(),
                "lagged prompt must answer at L even with history held"
            );
            drop(held);
        }
    }
    let reply = replies.recv().await.expect("ACP response");
    assert_eq!(reply.get("id"), Some(&json!(4)));
    assert!(replies.try_recv().is_err(), "prompt answered exactly once");
    stop.cancel();
    worker.await.expect("inbox shutdown");
    (*reply).clone()
}

#[tokio::test(flavor = "current_thread")]
async fn busy_prompt_recovers_retained_terminal_after_full_inbox_rebase() {
    for (reason, expected) in [
        (StopReason::MaxTokens, "max_tokens"),
        (StopReason::Unknown("future_reason".into()), "end_turn"),
    ] {
        let reply = busy_prompt_rebase_reply(SessionState::Running, Some(reason), &[]).await;
        assert_eq!(
            reply.pointer("/result/stopReason"),
            Some(&json!(expected)),
            "{reply}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn lagged_prompt_answers_stream_unavailable_at_l_with_history_held() {
    let reply = busy_prompt_rebase_reply_with_history(
        SessionState::Running,
        Some(StopReason::MaxTokens),
        &[],
        ReattachHistory::HeldThroughDeadline,
    )
    .await;
    assert_eq!(
        reply,
        json!({"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"Session event stream unavailable"}})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn busy_prompt_reports_unknown_when_full_inbox_rebase_loses_terminal() {
    let reply = busy_prompt_rebase_reply(SessionState::Idle, None, &[]).await;
    assert_unreadable(&reply);
}

fn assert_unreadable(reply: &Value) {
    assert_eq!(
        reply.pointer("/error/message"),
        Some(&json!(
            "the turn's outcome couldn't be read from the event stream; check the session before sending again"
        )),
        "{reply}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn busy_prompt_waits_for_same_turn_after_running_rebase() {
    let reply = busy_prompt_rebase_reply(SessionState::Running, None, &[terminal()]).await;
    assert_eq!(
        reply.pointer("/result/stopReason"),
        Some(&json!("max_tokens")),
        "{reply}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn busy_prompt_reports_unknown_when_a_different_turn_is_seen_after_rebase() {
    for event in [
        SessionEvent::TurnStarted {
            turn_id: "different-turn".into(),
            input_id: session_event_model::InputId::generate(),
        },
        ended("different-turn", StopReason::EndTurn),
    ] {
        let reply = busy_prompt_rebase_reply(SessionState::Running, None, &[event]).await;
        assert_unreadable(&reply);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn busy_prompt_reports_unknown_when_pending_action_rebase_becomes_idle() {
    use session_event_model::{
        ApprovalChoice, ApprovalEffect, ApprovalRequest, ApprovalScope, OfferedOption,
        OfferedOptionId, OfferedOptions, OptionsOrigin, PendingInteraction, PendingInteractions,
    };

    let request_id = "held-approval".to_owned();
    let pending = PendingInteractions::new(vec![PendingInteraction::Approval {
        approver: serde_json::from_value(json!({"kind":"human", "humanId":"approver"}))
            .expect("approver"),
        request: Box::new(ApprovalRequest {
            request_id: request_id.clone(),
            title: "Approve the action".into(),
            description: None,
            subject: None,
            options_origin: OptionsOrigin::AgentOffered,
            options: OfferedOptions::new(vec![OfferedOption {
                option_id: OfferedOptionId::new("allow").expect("option id"),
                label: "Allow".into(),
                choice: ApprovalChoice::new(ApprovalEffect::Allow, ApprovalScope::Once),
            }])
            .expect("options"),
        }),
    }])
    .expect("pending interaction");
    let reply = busy_prompt_rebase_reply(
        SessionState::RequiresAction { pending },
        None,
        &[
            SessionEvent::InteractionResolved { request_id },
            SessionEvent::StateChanged {
                state: SessionState::Idle,
            },
        ],
    )
    .await;
    assert_unreadable(&reply);
}

#[tokio::test(flavor = "current_thread")]
async fn saved_close_preserves_the_retiring_prompt_result_for_live_and_lagged_readers() {
    for capacity in [256, 1] {
        assert_cancelled_after_saved_close(capacity).await;
    }
}

async fn assert_cancelled_after_saved_close(capacity: usize) {
    use switchboard_session_events::{DurablePublicationOutcome, DurablePublisher};

    let root = tempfile::tempdir().expect("private root");
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (hub, joined) = collaboration_service::provider_hub_fixture(
        Arc::new(tokio::sync::Mutex::new(store)),
        clock.clone(),
        capacity,
    );
    let session: SessionRef = serde_json::from_value(json!({
        "endpoint": {"serviceId": Uuid::now_v7(), "endpointId": "cursor-local"},
        "sessionId": Uuid::now_v7(),
    }))
    .expect("session");
    let target = serde_json::from_value(serde_json::to_value(&session).unwrap()).unwrap();
    let incarnation = Uuid::now_v7();
    let stop = CancellationToken::new();
    let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
    inbox.install_incarnation(None, incarnation).expect("owner");
    let worker = tokio::spawn(worker.expect("inbox").run(stop.clone()));
    apply(&inbox, rebase(incarnation, 1, SessionState::Idle)).await;
    apply(
        &inbox,
        commit(
            incarnation,
            2,
            SessionEvent::TurnStarted {
                turn_id: TURN.into(),
                input_id: session_event_model::InputId::generate(),
            },
        ),
    )
    .await;

    let (output, mut replies) = bounded_acp_output(stop.clone());
    let mut observers = ProviderSessionObservers::new(joined.clone(), output.clone(), false);
    observers
        .attach(session.clone(), false, false)
        .await
        .expect("observer");
    let mut waiter = std::pin::pin!(stream_prompt(PromptEventStream {
        output,
        id: json!(3),
        turn_id: TURN.into(),
        events: joined.as_ref(),
        clock: clock.as_ref(),
        session: session.clone(),
        attachment: joined
            .attach(session.clone())
            .await
            .expect("prompt subscription"),
        observed: observers.observed_events[&session].clone(),
    }));
    assert!(futures_util::poll!(&mut waiter).is_pending());

    // The owner has submitted its real terminal batch, but the delivery task
    // has not run when the caller receives CloseFinished.
    let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox);
    let terminal = publisher.publish_commit(
        HubPublicationStamp {
            incarnation,
            sequence: 3,
        },
        vec![HubPublicationFact::Event(ended(
            TURN,
            StopReason::Cancelled,
        ))],
        0,
    );
    let (closed, delivered) = tokio::join!(biased;
        hub.publish_saved_state(&target, SessionState::Closed),
        terminal,
    );
    closed.expect("saved close");
    assert_eq!(delivered, DurablePublicationOutcome::Shown);
    // Do not poll the waiter until close has crossed the replay boundary.
    waiter.await;
    let reply = replies.recv().await.expect("ACP response");
    assert_eq!(reply["id"], 3);
    assert_eq!(reply["result"]["stopReason"], "cancelled", "{}", *reply);
    assert!(replies.try_recv().is_err(), "one response");
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Closed));
    stop.cancel();
    worker.await.expect("inbox shutdown");
}
