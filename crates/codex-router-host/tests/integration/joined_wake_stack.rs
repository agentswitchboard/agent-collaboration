#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    reason = "Fail at the unexpected reply or handover boundary."
)]
//! Signed native journeys through the real SDK, served MCP, machine link, and Central stores.

use std::{pin::pin, time::Duration};

use codex_router_host::provider_test_support::render_wake_notice;
use collaboration_protocol::{PushKind, parse_push_line};
use router_clock::ClockNow;
use runtime_primitives::SyncTime;
use switchboard_coordination_ports::message_tools::{
    MAX_INBOX_LIMIT, MessageInboxArguments, MessageInboxPage, MessageToolResult,
};
use switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, WakeAnswer, WakeDeliveryShowArguments, WakeDeliveryWriteArguments,
    WakeListArguments, WakeOperationShowArguments, WakeShowArguments, WakeToolRefusal,
    WakeToolResult, WakeWaitFirstFireArguments,
};
use switchboard_machine_core_store::{HandoffReceiptState, WakeHandoff};
use switchboard_message_custody::wake_handover::{WakeDeliveryRequest, WakeHandoverOutcome};
use workspace_model::{
    central_mail::{MessageBody, MessageDelivery, MessageRefusal},
    s4a_wake_wire::{
        WakeDeliveryFailureReason, WakeDeliveryState, WakeDeliveryView, WakeErrorCode,
        WakeOperationStatus,
    },
};

#[path = "joined_wake_stack/stack_fixture.rs"]
mod stack_fixture;
use stack_fixture::{Arranged, JoinedWakeStack, ObservedHandover, TEXT, Target};

fn assert_offer(
    request: &WakeDeliveryRequest,
    wake: &Arranged,
    target: &Target,
    mode: MessageDelivery,
) {
    assert_eq!(request.wake_id, wake.wake_id);
    assert_eq!(request.target, target.address);
    assert_eq!(request.text.as_str(), TEXT);
    assert_eq!(request.delivery, mode);
    assert_eq!(request.generation_guard.as_ref(), Some(&target.central_id));
}

#[tokio::test]
async fn arranged_wake_fires_through_central_reaches_mac_and_settles_accepted_with_wait_first_fire()
{
    let mut stack = JoinedWakeStack::start(true).await;
    let wake = stack.arrange(&stack.recipient, MessageDelivery::Auto).await;
    let client = stack.client.clone();
    let mut waiting = pin!(client.wake_wait_first_fire(WakeWaitFirstFireArguments {
        caller_session_id: Some(stack.caller.clone()),
        wake_id: wake.wake_id.clone(),
        timeout_seconds: 35.try_into().unwrap(),
        cursor: None,
    }));
    stack
        .clock
        .advance_to(SyncTime::from_unix_millis(
            wake.due.timestamp_millis() - 1_000,
        ))
        .unwrap();

    // The boundary wait is armed after Central answers the first observation.
    let boundary = stack.clock.monotonic_now().after(Duration::from_secs(35));
    tokio::select! {
        early = &mut waiting => panic!("the first-fire wait ended before the due mark: {early:?}"),
        observed = stack.wait_polls.wait_for(|deadline| *deadline == Some(boundary)) => drop(observed.unwrap()),
    }
    stack.fire(wake.due).await;
    stack.observe_kept(&wake).await;
    let at_push = stack.clock.monotonic_now();
    let fired = waiting.await.unwrap();
    assert_eq!(stack.clock.monotonic_now(), at_push);
    assert!(at_push < boundary);
    let WakeToolResult::Returned(FirstFireAnswer::Fired {
        due_at,
        occurrence_id,
        ..
    }) = fired
    else {
        panic!("the concurrent first-fire wait lost its wake: {fired:?}");
    };
    assert_eq!(due_at, wake.due);

    let mark = stack.drive_handover_mark(wake.due);
    let handover = stack.next_handover().await;
    assert_offer(
        &handover.request,
        &wake,
        &stack.recipient,
        MessageDelivery::Auto,
    );
    stack.wait_receipts(1).await;
    stack.observe_delivered(&handover.request).await;
    let accepted_at = stack.clock.utc_now();
    handover
        .complete
        .send(WakeHandoverOutcome::Accepted { accepted_at })
        .unwrap();
    stack
        .observe_owed(
            &wake.wake_id,
            &handover.request.message_id,
            WakeHandoff::Seen {
                completed_at: accepted_at,
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
    stack.confirm_final_receipts(mark, 1).await;
    let delivery = stack.delivery(&wake.wake_id).await;
    assert_eq!(delivery.state, WakeDeliveryState::Accepted);
    assert_eq!(delivery.occurrence_id, occurrence_id);

    assert_exact_wake_lookup(&mut stack, &handover.request).await;

    let caller = Some(stack.caller.clone());
    let shown = client
        .wake_show(WakeShowArguments {
            caller_session_id: caller.clone(),
            wake_id: wake.wake_id.clone(),
        })
        .await
        .unwrap();
    let WakeToolResult::Returned(WakeAnswer::Shown {
        wake: summary,
        text,
    }) = shown
    else {
        panic!("Central did not show the wake: {shown:?}");
    };
    assert_eq!(summary.wake_id, wake.wake_id);
    assert_eq!(summary.latest_delivery, Some(delivery));
    assert_eq!(text.as_str(), TEXT);
    let listed = client
        .wake_list(WakeListArguments {
            caller_session_id: caller.clone(),
            state: None,
            target: Some(stack.recipient.address.clone()),
            limit: Default::default(),
            after_wake_id: None,
        })
        .await
        .unwrap();
    let WakeToolResult::Returned(WakeAnswer::Listed {
        wakes,
        next_after_wake_id: None,
        ..
    }) = listed
    else {
        panic!("Central did not list the caller's wake: {listed:?}");
    };
    assert_eq!(wakes, [*summary]);
    let operation = client
        .wake_operation_show(WakeOperationShowArguments {
            caller_session_id: caller,
            operation_id: wake.operation_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        operation,
        WakeToolResult::Returned(WakeAnswer::OperationShown {
            operation_id, status: WakeOperationStatus::Applied { answer },
        }) if operation_id == wake.operation_id && matches!(
            answer.as_ref(), WakeAnswer::Created { wake_id, .. } if wake_id == &wake.wake_id
        )
    ));
    stack.close().await;
}

#[expect(
    clippy::panic,
    clippy::unwrap_used,
    reason = "Unexpected fixture replies need a test diagnostic."
)]
async fn assert_exact_wake_lookup(stack: &mut JoinedWakeStack, request: &WakeDeliveryRequest) {
    let label = "Joined wake Mac".to_owned().try_into().unwrap();
    let rendered = render_wake_notice(&request.target.machine_id, &label, request).unwrap();
    let notice = parse_push_line(&rendered).unwrap();
    assert_eq!(notice.kind, PushKind::Wake);
    assert_eq!(notice.link.push_id().as_str(), request.message_id.as_str());
    assert!(rendered.contains("📖 Load full message"));
    assert!(!rendered.contains(TEXT));
    stack.seed_newer_inbox_messages(MAX_INBOX_LIMIT + 1).await;

    let recent = MessageInboxArguments {
        caller_session_id: Some(stack.recipient.address.session_id.clone()),
        limit: Some(MAX_INBOX_LIMIT),
        message_id: None,
        link: None,
    };
    let result = stack.client.message_inbox(recent.clone()).await.unwrap();
    let MessageToolResult::Returned(page) = result else {
        panic!("the recipient could not read its inbox: {result:?}");
    };
    assert_eq!(page.messages.len(), usize::from(MAX_INBOX_LIMIT));
    assert!(
        page.messages
            .iter()
            .all(|message| message.message_id != request.message_id)
    );

    let exact = MessageInboxArguments {
        limit: None,
        link: Some(notice.link.to_string()),
        ..recent
    };
    let result = stack.client.message_inbox(exact.clone()).await.unwrap();
    let MessageToolResult::Returned(page) = result else {
        panic!("the recipient could not resolve the wake link: {result:?}");
    };
    let [retained] = page.messages.as_slice() else {
        panic!("the link should return one retained message: {page:?}");
    };
    assert_eq!(retained.target, request.target);
    assert_eq!(retained.message_id, request.message_id);
    assert!(
        matches!(&retained.body, MessageBody::Wake { wake_id, text, .. }
        if wake_id == &request.wake_id && text.as_str() == TEXT)
    );

    let explicit_id = stack
        .client
        .message_inbox(MessageInboxArguments {
            link: None,
            message_id: Some(request.message_id.clone()),
            ..exact.clone()
        })
        .await
        .unwrap();
    assert_eq!(explicit_id, MessageToolResult::Returned(page));

    let another_caller = stack
        .client
        .message_inbox(MessageInboxArguments {
            caller_session_id: Some(stack.other_recipient.address.session_id.clone()),
            ..exact
        })
        .await
        .unwrap();
    assert_eq!(
        another_caller,
        MessageToolResult::Returned(MessageInboxPage {
            resolved_senders: Default::default(),
            messages: Vec::new()
        })
    );
}

#[tokio::test]
async fn steer_and_generation_guard_refusals_flow_back_over_link_to_central_not_delivered() {
    let (stack, retired) = retire_steer_delivery().await;

    let request = WakeDeliveryWriteArguments {
        caller_session_id: Some(stack.caller.clone()),
        delivery_id: retired.delivery_id.clone(),
        operation_id: None,
    };
    let reply = stack.client.wake_retry_delivery(request).await.unwrap();
    assert!(
        matches!(&reply,
            WakeToolResult::Returned(WakeAnswer::DeliveryRetryScheduled { delivery_id, .. })
                if delivery_id == &retired.delivery_id
        ),
        "{reply:?}"
    );
    // Dispatch may start immediately. Inspect a single snapshot across that transition.
    let shown = stack
        .client
        .wake_delivery_show(WakeDeliveryShowArguments {
            caller_session_id: Some(stack.caller.clone()),
            delivery_id: retired.delivery_id.clone(),
        })
        .await
        .unwrap();
    assert!(
        matches!(&shown, WakeToolResult::Returned(WakeAnswer::DeliveryShown { delivery })
            if delivery.delivery_id == retired.delivery_id
            && matches!(delivery.state, WakeDeliveryState::Undispatched | WakeDeliveryState::Dispatching)
        ),
        "{shown:?}"
    );
    stack.close().await;
}

#[tokio::test]
async fn only_the_creator_can_recover_a_retired_delivery_over_the_session_link() {
    let (stack, retired) = retire_steer_delivery().await;
    let unrelated = WakeDeliveryWriteArguments {
        caller_session_id: Some(stack.other_recipient.address.session_id.clone()),
        delivery_id: retired.delivery_id.clone(),
        operation_id: None,
    };

    for refusal in [
        stack
            .client
            .wake_retry_delivery(unrelated.clone())
            .await
            .unwrap(),
        stack
            .client
            .wake_discard_delivery(unrelated.clone())
            .await
            .unwrap(),
    ] {
        assert!(
            matches!(&refusal, WakeToolResult::Refused(WakeToolRefusal::Operation(error))
            if error.code == WakeErrorCode::NotAuthorized
            && error.delivery_id.as_ref() == Some(&retired.delivery_id)),
            "{refusal:?}"
        );
    }
    assert_eq!(stack.delivery(&retired.wake_id).await, retired);

    let discard = WakeDeliveryWriteArguments {
        caller_session_id: Some(stack.caller.clone()),
        ..unrelated
    };
    let answer = stack.client.wake_discard_delivery(discard).await.unwrap();
    assert!(
        matches!(&answer,
            WakeToolResult::Returned(WakeAnswer::RetiredDeliveryDiscarded { delivery_id, .. })
                if delivery_id == &retired.delivery_id
        ),
        "{answer:?}"
    );
    let discarded = stack.delivery(&retired.wake_id).await;
    assert_eq!(discarded.delivery_id, retired.delivery_id);
    assert_eq!(
        discarded.failure_reason,
        Some(WakeDeliveryFailureReason::Discarded)
    );
    stack.close().await;
}

async fn retire_steer_delivery() -> (JoinedWakeStack, WakeDeliveryView) {
    let mut stack = JoinedWakeStack::start(true).await;
    let steer = stack
        .arrange(&stack.recipient, MessageDelivery::Steer)
        .await;
    let guarded = stack
        .arrange(&stack.other_recipient, MessageDelivery::Auto)
        .await;
    assert_eq!(steer.due, guarded.due);
    stack.fire(steer.due).await;
    stack.observe_kept(&steer).await;
    stack.observe_kept(&guarded).await;
    let mark = stack.drive_handover_mark(steer.due);
    let first = stack.next_handover().await;
    stack.wait_receipts(2).await;
    let mut first_steer_message = None;
    let mut handover = first;
    for index in 0..2 {
        if handover.request.wake_id == steer.wake_id {
            assert_offer(
                &handover.request,
                &steer,
                &stack.recipient,
                MessageDelivery::Steer,
            );
            assert!(
                first_steer_message
                    .replace(handover.request.message_id.clone())
                    .is_none()
            );
            refuse(&mut stack, handover, MessageRefusal::CannotSteer).await;
        } else {
            assert_offer(
                &handover.request,
                &guarded,
                &stack.other_recipient,
                MessageDelivery::Auto,
            );
            // Central admitted the guard. The test port sees a different active local ID.
            assert_ne!(
                handover.request.generation_guard.as_ref(),
                Some(&stack.recipient.central_id)
            );
            refuse(&mut stack, handover, MessageRefusal::UnknownSession).await;
        }
        if index == 0 {
            handover = stack.next_handover().await;
        } else {
            break;
        }
    }
    stack.confirm_final_receipts(mark, 2).await;
    assert_eq!(
        stack.delivery(&guarded.wake_id).await.state,
        WakeDeliveryState::NotDelivered
    );
    let retrying = stack.delivery(&steer.wake_id).await;
    assert_eq!(retrying.state, WakeDeliveryState::Undispatched);

    // CannotSteer earns one retry. It is the same delivery with a fresh mail message.
    let retry_due = steer.due + chrono::TimeDelta::minutes(5);
    stack.fire(retry_due).await;
    stack.observe_kept(&steer).await;
    let retry_mark = stack.drive_handover_mark(retry_due);
    let retry = stack.next_handover().await;
    assert_offer(
        &retry.request,
        &steer,
        &stack.recipient,
        MessageDelivery::Steer,
    );
    assert_ne!(retry.request.message_id, first_steer_message.unwrap());
    stack.wait_receipts(1).await;
    refuse(&mut stack, retry, MessageRefusal::CannotSteer).await;
    stack.confirm_final_receipts(retry_mark, 1).await;
    let retired = stack.delivery(&steer.wake_id).await;
    assert_eq!(retired.delivery_id, retrying.delivery_id);
    assert_eq!(retired.state, WakeDeliveryState::NotDelivered);
    assert_eq!(
        retired.failure_reason,
        Some(WakeDeliveryFailureReason::RetryableRefusal)
    );
    (stack, retired)
}

async fn refuse(stack: &mut JoinedWakeStack, handover: ObservedHandover, reason: MessageRefusal) {
    stack.observe_delivered(&handover.request).await;
    handover
        .complete
        .send(WakeHandoverOutcome::Refused(reason))
        .unwrap();
    stack
        .observe_owed(
            &handover.request.wake_id,
            &handover.request.message_id,
            WakeHandoff::Refused {
                reason,
                receipt: HandoffReceiptState::Owed,
            },
        )
        .await;
}

#[tokio::test]
async fn unregistered_session_proof_stand_in_refuses_wake_calls_without_forging_secret() {
    let stack = JoinedWakeStack::start(false).await;
    let outcome = stack
        .client
        .wake_send(stack.send_args(&stack.recipient, MessageDelivery::Auto))
        .await
        .unwrap();
    assert_eq!(
        outcome,
        WakeToolResult::Refused(WakeToolRefusal::SessionNotAdmitted)
    );
    stack.assert_no_wakes().await;
    stack.close().await;
}
