//! T-0185: what an agent reads on the wire when nobody answered its ask, and
//! what its endpoint is told so that it can correct a program that shows every
//! such answer as a refusal.

use std::sync::Arc;

use acp_client_runtime::{
    NoAnswerCarrier, UnansweredAskKind,
    approval_bridge::{NoAnswerReason, UnansweredAsk},
};
use approval_request_protocol::{DecidedBy, HolderEnding, OfferedOptionId, ProviderCancellation};
use serde_json::{Value, json};
use switchboard_approval_ports::{
    ApprovalHarnessPort, LocalApprovalRefusal, ProviderAskEnding, ReplyHandoverKind, ReplyKind,
    ReplySubmissionKind, ReplyableStopCause, WaitingRequestId,
};

use crate::{
    approval_bridge_support::{
        ConnectedWireFixture, OutsideCustody, SESSION, setup_connected_client_of,
    },
    test_behavior::NoAnswerCarrierBehavior,
};

const PASSES_ERRORS_ON: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::ErrorCarriesReason,
    question: NoAnswerCarrier::CancelledThenMessage,
};
const CALLS_ALL_A_DENIAL: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::CancelledThenMessage,
    question: NoAnswerCarrier::CancelledThenMessage,
};
const PLAIN: NoAnswerCarrierBehavior = NoAnswerCarrierBehavior {
    permission: NoAnswerCarrier::Cancelled,
    question: NoAnswerCarrier::Cancelled,
};

fn permission_request(id: u64, title: &str) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {"toolCallId": "tool-1", "title": title, "kind": "execute"},
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
            ]
        }
    })
}

fn cancelled(id: u64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}

fn permission_ending(ending: HolderEnding<OfferedOptionId, ProviderCancellation>) -> ReplyKind {
    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval { ending })
}

fn timed_out() -> ReplyKind {
    permission_ending(HolderEnding::TimedOut {})
}

fn answer(fixture: &ConnectedWireFixture, wait: &WaitingRequestId, reply: ReplyKind) {
    let outcome = fixture.harness.submit_started_reply(
        fixture
            .custody_values
            .started_reply_submission(wait.clone(), reply),
    );
    assert_eq!(
        outcome.kind(),
        ReplySubmissionKind::Handover(ReplyHandoverKind::HandedToConnection)
    );
}

/// The agent's answer and what its endpoint was told, when one permission ends
/// as `reply`.
#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "A fixture without its lease or its one ask must fail its test."
)]
async fn one_permission(
    behavior: NoAnswerCarrierBehavior,
    reply: ReplyKind,
) -> (Value, Vec<UnansweredAsk>) {
    let mut fixture =
        setup_connected_client_of(Arc::new(behavior), OutsideCustody::ManagedRefusal).await;
    let lease = fixture
        .client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
        .expect("lease");
    fixture.peer.send(permission_request(10, "Run tests")).await;
    let waits = fixture.custody.wait_admitted(1).await;

    answer(&fixture, &waits[0], reply);
    let on_the_wire = fixture.peer.read().await;

    assert_eq!(fixture.unanswered_asks.open(), [1, 0]);
    let told = fixture.unanswered_asks.ended();
    drop(lease);
    fixture.client.shutdown().await;
    (on_the_wire, told)
}

fn unanswered(kind: UnansweredAskKind, title: &str, reason: NoAnswerReason) -> UnansweredAsk {
    UnansweredAsk {
        kind,
        title: title.to_owned(),
        reason,
    }
}

#[tokio::test]
async fn a_program_that_passes_errors_on_reads_why_there_is_no_answer() {
    let (timed_out, told) = one_permission(PASSES_ERRORS_ON, timed_out()).await;
    assert_eq!(
        timed_out,
        json!({"jsonrpc":"2.0","id":10,"error":{"code":-32000,"message":
            "No answer: this approval request timed out after 1 hour. Nobody refused it. It did \
             not run. You may ask again if you still need it."}})
    );
    assert_eq!(told, [], "it needs no second message");

    let not_saved = ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitNotSaved);
    let (not_asked, _) = one_permission(PASSES_ERRORS_ON, not_saved).await;
    assert_eq!(
        not_asked,
        json!({"jsonrpc":"2.0","id":10,"error":{"code":-32000,"message":
            "This approval request could not be put to anyone. Nobody refused it. It did not \
             run. Asking again right away will most likely end the same way: go on without it if \
             you can, or say in your answer that you are waiting for it."}})
    );
}

#[tokio::test]
async fn a_program_that_calls_all_a_denial_is_answered_cancelled_and_reported() {
    let (answered, told) = one_permission(CALLS_ALL_A_DENIAL, timed_out()).await;
    assert_eq!(answered, cancelled(10));
    assert_eq!(
        told,
        [unanswered(
            UnansweredAskKind::Permission,
            "Run tests",
            NoAnswerReason::TimedOut
        )]
    );

    let (answered, told) = one_permission(PLAIN, timed_out()).await;
    assert_eq!(answered, cancelled(10));
    assert_eq!(told, [], "`cancelled` is not false there");
}

#[tokio::test]
async fn a_refusal_and_a_stopped_turn_read_as_before() {
    for behavior in [|| PASSES_ERRORS_ON, || CALLS_ALL_A_DENIAL] {
        let denied = permission_ending(HolderEnding::Decided {
            answer: OfferedOptionId::new(2).expect("deny"),
            by: DecidedBy::Person {
                person_id: "01900000-0000-7000-8000-000000000099".parse().expect("id"),
            },
        });
        let (answered, told) = one_permission(behavior(), denied).await;
        assert_eq!(
            answered,
            json!({"jsonrpc":"2.0","id":10,
                "result":{"outcome":{"outcome":"selected","optionId":"deny"}}})
        );
        assert_eq!(told, []);

        let stopped = ReplyKind::LocalRefusal(LocalApprovalRefusal::WaitStopped(
            ReplyableStopCause::TurnStopped,
        ));
        let (answered, told) = one_permission(behavior(), stopped).await;
        assert_eq!(answered, cancelled(10));
        assert_eq!(told, []);
    }
}

#[tokio::test]
async fn a_question_nobody_answered_is_reported_as_a_question() {
    let mut fixture =
        setup_connected_client_of(Arc::new(PASSES_ERRORS_ON), OutsideCustody::ManagedRefusal).await;
    let lease = fixture
        .client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
        .expect("lease");
    fixture
        .peer
        .send(
            json!({"jsonrpc":"2.0","id":12,"method":"elicitation/create","params":{
            "mode":"form","sessionId":SESSION,"message":"Which branch?",
            "requestedSchema":{"type":"object","properties":{"note":{"type":"string"}}}}}),
        )
        .await;
    let waits = fixture.custody.wait_admitted(1).await;

    answer(
        &fixture,
        &waits[0],
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::TimedOut {},
        }),
    );

    assert_eq!(
        fixture.peer.read().await,
        json!({"jsonrpc":"2.0","id":12,"result":{"action":"cancel"}})
    );
    assert_eq!(
        fixture.unanswered_asks.ended(),
        [unanswered(
            UnansweredAskKind::Question,
            "Which branch?",
            NoAnswerReason::TimedOut
        )]
    );
    drop(lease);
    fixture.client.shutdown().await;
}

#[tokio::test]
async fn every_way_an_ask_stops_waiting_is_counted_once() {
    // Arrange: four open asks of one run.
    let mut fixture =
        setup_connected_client_of(Arc::new(CALLS_ALL_A_DENIAL), OutsideCustody::ManagedRefusal)
            .await;
    let lease = fixture
        .client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
        .expect("lease");
    for id in 10..14 {
        fixture.peer.send(permission_request(id, "Run tests")).await;
    }
    let waits = fixture.custody.wait_admitted(4).await;
    let values = &fixture.custody_values;

    // Act: one is answered; one is revoked, then released; one is released;
    // the connection closes under the last.
    answer(&fixture, &waits[0], timed_out());
    fixture
        .harness
        .revoke_wait_binding(values.revoke_wait_binding(waits[1].clone()));
    let _revoked = fixture
        .harness
        .release_unstarted_wait(values.release_unstarted_wait(waits[1].clone()));
    let _released = fixture
        .harness
        .release_unstarted_wait(values.release_unstarted_wait(waits[2].clone()));
    drop(lease);
    let unanswered_asks = Arc::clone(&fixture.unanswered_asks);
    fixture.client.shutdown().await;

    // Assert
    assert_eq!(unanswered_asks.open(), [1, 2, 3, 4, 3, 2, 1, 0]);
    assert_eq!(unanswered_asks.ended().len(), 1);
    let ended = unanswered_asks.ended.lock().expect("lock");
    let (run, _) = &ended[0];
    assert_eq!(run.provider_session_id, SESSION);
    assert_eq!(run.incarnation, fixture.run.incarnation);
    assert_eq!(run.generation, fixture.run.generation);
}

#[tokio::test]
async fn an_unshowable_permission_with_custody_tells_the_true_reason_without_cancelling() {
    let duplicate = (
        json!([
            {"optionId": "same", "name": "Allow", "kind": "allow_once"},
            {"optionId": "same", "name": "Deny", "kind": "reject_once"}
        ]),
        "has a shape that cannot be shown: duplicate option id \"same\"",
    );
    let empty_id = (
        json!([{"optionId": "", "name": "Allow", "kind": "allow_once"}]),
        "has a shape that cannot be shown: an option has an empty id",
    );
    for (options, expected_detail) in [duplicate, empty_id] {
        for (behavior, passes_errors_on) in [(PASSES_ERRORS_ON, true), (CALLS_ALL_A_DENIAL, false)]
        {
            let mut fixture =
                setup_connected_client_of(Arc::new(behavior), OutsideCustody::ManagedRefusal).await;
            let lease = fixture
                .client
                .owner_approval_bindings()
                .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
                .expect("lease");
            let mut request = permission_request(10, "Run tests");
            request["params"]["options"] = options.clone();
            fixture.peer.send(request).await;

            let answered = fixture.peer.read().await;
            fixture.peer.sync().await;

            assert_eq!(
                fixture
                    .managed_cancel_calls
                    .load(std::sync::atomic::Ordering::SeqCst),
                0,
                "an unshowable ask with custody must never fall through to managed refusal or cancel the turn"
            );
            let expected_reason = NoAnswerReason::CannotShow {
                kind: UnansweredAskKind::Permission,
                detail: expected_detail.to_owned(),
            };
            if passes_errors_on {
                assert_eq!(answered["error"]["code"], -32000);
                assert_eq!(
                    answered["error"]["message"],
                    expected_reason.tool_result_words()
                );
                assert_eq!(fixture.unanswered_asks.ended(), []);
            } else {
                assert_eq!(answered, cancelled(10));
                assert_eq!(
                    fixture.unanswered_asks.ended(),
                    vec![unanswered(
                        UnansweredAskKind::Permission,
                        "Run tests",
                        expected_reason,
                    )]
                );
            }
            drop(lease);
            fixture.client.shutdown().await;
        }
    }
}

#[tokio::test]
async fn a_session_without_custody_keeps_managed_policy_refusal_for_every_program() {
    use crate::approval_bridge_support::{
        LiveSignal, WirePayloads, deterministic_turn_id, open_scripted_wire_of,
    };
    use provider_session_machines::{SessionGeneration, session_owner::OwnerIncarnation};
    use router_clock::ManualClock;
    use session_event_model::{
        ApprovalRequest, QuestionRequest, QuestionResponse,
        managed_interaction_refusal::ManagedInteractionRefusal,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use switchboard_harness_contracts::{
        ApprovalContext, Decision, ExactTurn, RequestCancellation, RequestCancellationSignal,
        RequestFuture, RequestPolicy, StopRequestsCause, TransportRun, TurnMembership,
    };

    struct RefusingPolicy(Arc<AtomicUsize>);
    impl RequestPolicy<WirePayloads> for RefusingPolicy {
        fn decide_approval(
            &self,
            _: ApprovalContext<u64>,
            _: ApprovalRequest,
            _: RequestCancellation,
        ) -> RequestFuture<'_, Decision<acp_client_runtime::ApprovalPortOutcome>> {
            Box::pin(async { Decision::Answer(acp_client_runtime::ApprovalPortOutcome::Cancelled) })
        }
        fn decide_question(
            &self,
            _: ApprovalContext<u64>,
            _: QuestionRequest,
            _: RequestCancellation,
        ) -> RequestFuture<'_, Decision<QuestionResponse>> {
            Box::pin(async { Decision::Answer(QuestionResponse::Cancelled) })
        }
        fn operation_id(&self, context: &u64) -> u64 {
            *context
        }
        fn binding_retirement(&self, _: &u64) -> Arc<dyn RequestCancellationSignal> {
            Arc::new(LiveSignal)
        }
        fn bind_owner_scope(&self, _: &mut u64, _: ExactTurn) {}
        fn managed_refusal(&self) -> Option<ManagedInteractionRefusal> {
            Some(ManagedInteractionRefusal::SessionWithoutApprovals)
        }
        fn cancel_after_managed_refusal(&self, _: ApprovalContext<u64>) -> RequestFuture<'_, ()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }
        fn stop_all(&self, _: u64, _: ExactTurn, _: StopRequestsCause) -> RequestFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    for behavior in [PASSES_ERRORS_ON, CALLS_ALL_A_DENIAL] {
        let cancel_calls = Arc::new(AtomicUsize::new(0));
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let (client, mut peer) = open_scripted_wire_of::<WirePayloads>(
            Arc::new(RefusingPolicy(Arc::clone(&cancel_calls))),
            Arc::new(behavior),
            clock,
        )
        .await;
        let run = TransportRun {
            incarnation: OwnerIncarnation(uuid::Uuid::from_u128(1)),
            generation: SessionGeneration::from_number(1),
        };
        let turn = deterministic_turn_id(1);
        client.owner_wire().open_route(run, SESSION.to_owned());
        assert!(client.owner_wire().activate_route(run));
        client.owner_wire().apply_membership(
            run.incarnation,
            TurnMembership::ObservedEligible {
                run: run.generation,
                turn,
            },
        );
        let lease = client
            .owner_approval_bindings()
            .install(SESSION.to_owned(), run, turn, 1)
            .expect("lease");

        peer.send(permission_request(10, "Run tests")).await;
        let answered = peer.read().await;
        peer.sync().await;

        assert_eq!(answered, cancelled(10));
        assert_eq!(cancel_calls.load(Ordering::SeqCst), 1);
        drop(lease);
        client.shutdown().await;
    }
}

#[tokio::test]
async fn cursors_question_without_an_answer_is_cancelled_and_reported_once() {
    // Arrange: Cursor's permission needs no correction, its question does.
    let cursor = NoAnswerCarrierBehavior {
        permission: NoAnswerCarrier::Cancelled,
        question: NoAnswerCarrier::CancelledThenMessage,
    };
    let mut fixture =
        setup_connected_client_of(Arc::new(cursor), OutsideCustody::ManagedRefusal).await;
    let lease = fixture
        .client
        .owner_approval_bindings()
        .install(SESSION.to_owned(), fixture.run, fixture.turn, 1)
        .expect("lease");
    fixture
        .peer
        .send(json!({
            "jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": SESSION,
                "update": {
                    "sessionUpdate": "tool_call", "toolCallId": "tool-1", "title": "Ask",
                    "kind": "other", "status": "pending"
                }
            }
        }))
        .await;
    fixture.peer.sync().await;
    fixture
        .peer
        .send(json!({
            "jsonrpc": "2.0", "id": 11, "method": "cursor/ask_question", "params": {
                "toolCallId": "tool-1", "title": "Which branch?",
                "questions": [{
                    "id": "q1", "prompt": "Pick one",
                    "options": [{"id": "opt-a", "label": "A"}], "allowMultiple": false
                }]
            }
        }))
        .await;
    let waits = fixture.custody.wait_admitted(1).await;

    // Act
    answer(
        &fixture,
        &waits[0],
        ReplyKind::CentralEnding(ProviderAskEnding::ProviderQuestion {
            ending: HolderEnding::TimedOut {},
        }),
    );

    // Assert
    assert_eq!(fixture.peer.read().await, cancelled(11));
    assert_eq!(
        fixture.unanswered_asks.ended(),
        [unanswered(
            UnansweredAskKind::Question,
            "Which branch?",
            NoAnswerReason::TimedOut
        )]
    );
    drop(lease);
    fixture.client.shutdown().await;
}
