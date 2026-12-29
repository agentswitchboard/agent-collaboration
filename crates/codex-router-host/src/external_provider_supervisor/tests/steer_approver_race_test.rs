use super::*;
/// F3 follow-ups: a mail-started turn under approver A takes an API steer
/// naming B. The injection reply, the turn's end (its settlement), and more
/// settlements than the supervisor retains (evicting the turn's record) all
/// land before the steer reads the approver. The steer still names A.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_whose_turn_ended_and_was_evicted_before_it_read_the_approver_still_names_it() {
    // Arrange: mail starts the held turn under A.
    let session = steering_session().await;
    let approver_a = human("approver-a");
    let approver_b = human("approver-b");
    let mailed_operation = OperationId::generate();
    let (published, release_publication) = session
        .supervisor
        .pause_after_result_publication(mailed_operation.clone());
    let mailed = session
        .supervisor
        .submit_delivery_prompt_contents(ProviderPromptContentsRequest {
            operation_id: mailed_operation.clone(),
            input_id: session_event_model::InputId::generate(),
            target: session.target.clone(),
            requested_by: approver_a.clone(),
            approver: approver_a.clone(),
            input: acp_client_runtime::ProviderTurnInput::Prompt(
                session_event_model::ProviderSubmission::plain(vec![
                    session_event_model::PromptContent::text("first".to_owned())
                        .expect("mail text"),
                ]),
            ),
            busy: PromptBusyPolicy::RefuseBusy,
        })
        .await;
    while recorded_requests(&session.receipt, "session/prompt") < 1 {
        tokio::task::yield_now().await;
    }
    let (steer_replied, continue_steer) = session.supervisor.pause_next_steer_after_reply();

    // Act: B's prompt is injected; the turn ends and settles; only then does
    // the steer go on to read the approver.
    let steered_operation = OperationId::generate();
    let steer = tokio::spawn({
        let supervisor = Arc::clone(&session.supervisor);
        let request = ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            operation_id: steered_operation.clone(),
            input_id: None,
            target: session.target.clone(),
            generation: None,
            requested_by: approver_b.clone(),
            approver: approver_b.clone(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: MessageText::try_from("second".to_owned()).expect("prompt"),
            },
        };
        async move { supervisor.prompt(request).await }
    });
    steer_replied
        .await
        .expect("the steer's injection reply arrived");
    node_test_fixture::release_fixture(&session.receipt, ".release").expect("release the turn");
    let turn_settled = session
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: mailed_operation.clone(),
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    published.await.expect("the turn's result is visible");
    for _ in 0..=MAX_RETAINED_SETTLEMENTS {
        let other = OperationId::generate();
        session.supervisor.hold_live_operation(other.clone());
        assert!(session.supervisor.publish_held_result(&other).await);
    }
    let evicted = session
        .supervisor
        .held_result_for_test(&mailed_operation)
        .is_none();
    let _released = release_publication.send(());
    let _continued = continue_steer.send(());
    let submitted = steer.await.expect("steer task");
    let steered = session
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: steered_operation,
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    let stopped = session.supervisor.shutdown().await;

    // Assert: the turn had settled before the read, and the steer names A.
    assert!(
        matches!(mailed, Ok(ProviderPromptDispatch::Submitted)),
        "{mailed:?}"
    );
    assert!(
        matches!(
            &turn_settled,
            Ok(collaboration_protocol::ConversationOperationWaitResult {
                output: collaboration_protocol::ConversationOperationWaitOutput::Available {
                    settlement: ConversationOperationSettlement::PromptCompleted { .. }
                },
                ..
            })
        ),
        "the mail turn settled before the steer read its approver: {turn_settled:?}"
    );
    assert!(evicted, "the turn's settlement and record were evicted");
    assert!(submitted.is_ok(), "the steer was admitted: {submitted:?}");
    match steered {
        Ok(collaboration_protocol::ConversationOperationWaitResult {
            output:
                collaboration_protocol::ConversationOperationWaitOutput::Available {
                    settlement: ConversationOperationSettlement::Steered { turn_approver, .. },
                },
            ..
        }) => assert_eq!(
            turn_approver,
            Some(approver_a),
            "the joined turn's approver"
        ),
        other => panic!("expected a steered settlement, got {other:?}"),
    }
    stopped.expect("supervisor shutdown");
}

/// Oracle: D1 spec R12 and program design C1, with the Reviewer's F3 at
/// f11cb0c38: the steer began while turn A ran, but before its injection A
/// ended and turn C (approver C) started, so the injection joined C. C then
/// ends and more settlements than are retained evict its record before the
/// steer reads it. The steer still names C, the turn it actually joined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steer_into_a_turn_that_replaced_the_running_one_names_that_turns_approver() {
    // Arrange: every prompt's turn is held until its own release file.
    let session = steering_session_on("provider-steering-agent.ts", "fixture-session", |receipt| {
        vec![
            "send-race".to_owned(),
            receipt.display().to_string(),
            "hold-each-prompt".to_owned(),
        ]
    })
    .await;
    let approver_a = human("approver-a");
    let approver_b = human("approver-b");
    let approver_c = human("approver-c");
    let prompt = |operation_id: &OperationId,
                  approver: &collaboration_protocol::ProviderIdentity,
                  text: &str| {
        ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            operation_id: operation_id.clone(),
            input_id: None,
            target: session.target.clone(),
            generation: None,
            requested_by: approver.clone(),
            approver: approver.clone(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: MessageText::try_from(text.to_owned()).expect("prompt"),
            },
        }
    };
    let turn_a = OperationId::generate();
    session
        .supervisor
        .prompt(prompt(&turn_a, &approver_a, "first"))
        .await
        .expect("turn A starts");
    while recorded_requests(&session.receipt, "session/prompt") < 1 {
        tokio::task::yield_now().await;
    }
    let (steer_pinned, inject) = session.supervisor.pause_next_steer_before_injection();
    let (steer_replied, read_approver) = session.supervisor.pause_next_steer_after_reply();

    // Act: B's steer is held before its injection; A ends and C starts; the
    // steer joins C; C ends and its record is evicted before the read.
    let steered_operation = OperationId::generate();
    let steer = tokio::spawn({
        let supervisor = Arc::clone(&session.supervisor);
        let request = prompt(&steered_operation, &approver_b, "second");
        async move { supervisor.prompt(request).await }
    });
    steer_pinned
        .await
        .expect("the steer is pinned before its injection");
    node_test_fixture::release_fixture(&session.receipt, ".release-1").expect("release turn A");
    let a_settled = session
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: turn_a.clone(),
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    let turn_c = OperationId::generate();
    let (published, release_publication) = session
        .supervisor
        .pause_after_result_publication(turn_c.clone());
    session
        .supervisor
        .prompt(prompt(&turn_c, &approver_c, "third"))
        .await
        .expect("turn C starts");
    while recorded_requests(&session.receipt, "session/prompt") < 2 {
        tokio::task::yield_now().await;
    }
    let _injected = inject.send(());
    steer_replied
        .await
        .expect("the steer's injection reply arrived");
    node_test_fixture::release_fixture(&session.receipt, ".release-2").expect("release turn C");
    let c_settled = session
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: turn_c.clone(),
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    published.await.expect("turn C's result is visible");
    for _ in 0..=MAX_RETAINED_SETTLEMENTS {
        let other = OperationId::generate();
        session.supervisor.hold_live_operation(other.clone());
        assert!(session.supervisor.publish_held_result(&other).await);
    }
    let c_evicted = session.supervisor.held_result_for_test(&turn_c).is_none();
    let _released = release_publication.send(());
    let _read = read_approver.send(());
    let submitted = steer.await.expect("steer task");
    let steered = session
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: steered_operation,
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    let stopped = session.supervisor.shutdown().await;

    // Assert
    assert!(
        a_settled.is_ok(),
        "turn A ended before the injection: {a_settled:?}"
    );
    assert!(
        c_settled.is_ok(),
        "turn C ended before the read: {c_settled:?}"
    );
    assert!(c_evicted, "turn C's settlement was evicted");
    assert!(submitted.is_ok(), "the steer was admitted: {submitted:?}");
    match steered {
        Ok(collaboration_protocol::ConversationOperationWaitResult {
            output:
                collaboration_protocol::ConversationOperationWaitOutput::Available {
                    settlement: ConversationOperationSettlement::Steered { turn_approver, .. },
                },
            ..
        }) => assert_eq!(
            turn_approver,
            Some(approver_c),
            "the joined turn's approver"
        ),
        other => panic!("expected a steered settlement, got {other:?}"),
    }
    stopped.expect("supervisor shutdown");
}

#[tokio::test]
async fn operation_cancel_interrupts_an_input_taken_while_cancel_waited_for_admission() {
    use collaboration_protocol::{
        ConversationCancelRequest, MessageDelivery, ProviderPromptStopReason,
    };

    let rig = steering_session_on_clock(
        "cursor-settings-agent.ts",
        "reactive-session-1",
        |receipt| {
            vec![
                "reactive".to_owned(),
                receipt.display().to_string(),
                "hold-first-prompt-open".to_owned(),
                "prompt-directives".to_owned(),
            ]
        },
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    )
    .await;
    let prompt = |text: &str, delivery| ConversationPromptRequest {
        delivery,
        operation_id: OperationId::generate(),
        input_id: None,
        target: rig.target.clone(),
        generation: Some(binding().generation),
        requested_by: rig.target.clone().into(),
        approver: rig.target.clone().into(),
        prompt: collaboration_protocol::MessageContent::HumanUser {
            text: MessageText::try_from(text.to_owned()).expect("prompt text"),
        },
    };
    rig.supervisor
        .prompt(prompt("first", MessageDelivery::Auto))
        .await
        .expect("first prompt");
    while recorded_requests(&rig.receipt, "session/prompt") != 1 {
        tokio::task::yield_now().await;
    }
    let queued_request = prompt("hold-open", MessageDelivery::Queue);
    let requested = queued_request.operation_id.clone();
    let requested_id = uuid::Uuid::parse_str(requested.as_str()).expect("prompt operation UUID");
    rig.supervisor
        .prompt(queued_request)
        .await
        .expect("queued prompt");
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("session owner");
    let mut snapshots = owner.snapshots();
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .queue
                .iter()
                .any(|entry| !entry.started && entry.input.operation == requested_id)
        })
        .await
        .expect("target still queued");

    let (entered, reached) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    *rig.supervisor
        .controller
        .test_state()
        .cancel_admission_test_pause
        .lock()
        .expect("test pause") = Some(AdmissionTestPause {
        entered,
        release: released,
    });
    let cancel = OperationId::generate();
    rig.supervisor
        .cancel(ConversationCancelRequest {
            operation_id: cancel.clone(),
            target_operation_id: requested.clone(),
            target: rig.target.clone(),
            generation: Some(binding().generation),
            requested_by: rig.target.clone().into(),
            approver: rig.target.clone().into(),
        })
        .await
        .expect("cancel operation admitted at Host");
    reached.await.expect("cancel waiting at owner admission");
    node_test_fixture::release_fixture(&rig.receipt, ".release").expect("finish first prompt");
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .foreground
                .as_ref()
                .is_some_and(|input| input.operation == requested_id)
        })
        .await
        .expect("queued input became the foreground");
    while recorded_requests(&rig.receipt, "session/prompt") != 2 {
        tokio::task::yield_now().await;
    }
    release
        .send(())
        .expect("send cancellation after writer takes the queued input");

    let wait_request = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(10).expect("bounded wait"),
    };
    let cancelled = rig
        .supervisor
        .wait(wait_request(cancel))
        .await
        .expect("cancel the foreground by operation");
    assert!(
        matches!(cancelled.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::CancelRequested { target_operation_id, .. }
    } if target_operation_id == requested)
    );
    let stopped = rig
        .supervisor
        .wait(wait_request(requested))
        .await
        .expect("prompt finishes");
    assert!(matches!(
        stopped.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::PromptCompleted {
                stop_reason: ProviderPromptStopReason::Cancelled,
                ..
            }
        }
    ));
    assert_eq!(recorded_requests(&rig.receipt, "session/cancel"), 1);
    rig.supervisor.shutdown().await.expect("fixture shutdown");
}
