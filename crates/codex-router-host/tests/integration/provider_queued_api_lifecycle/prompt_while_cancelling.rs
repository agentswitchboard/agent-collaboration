//! A prompt that comes while a turn is being cancelled. The program holds that turn open and
//! does not listen, so the cancel stays under way until the test releases it.

use super::lifecycle_host::{
    CURSOR_ENDPOINT, HostRoot, LifecycleHost, SHORT_WAIT, cursor_reactive, human, private_root,
    prompt_texts, recorded, release, until_recorded,
};
use super::prompt_loads_session::cancel;
use super::recording_behind::while_time_passes;
use super::{completed, texts};
use collaboration_protocol::{
    ConversationOperationQueueState, ConversationPromptRequest, MessageContent, MessageDelivery,
    OperationId, ProviderPromptStopReason,
};
use std::{sync::Arc, time::Duration};

/// Another prompt waits already. The new one names no delivery: its admission answers while the
/// cancel is still under way, and it is sent after the one before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prompt_during_a_cancel_is_told_at_once_that_it_waits() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    // Once the cancel is under way this clock stands still: no deadline of the cancel passes.
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let host = LifecycleHost::start_on_clock(
        HostRoot::Owned(private_root()),
        cursor_reactive(&receipt, &["hold-first-prompt"]),
        CURSOR_ENDPOINT,
        Some(clock.clone()),
    )
    .await;
    let owner = human("cancel-owner");
    let target = host.create(&owner).await;
    let first = OperationId::generate();
    let _held = host.spawn_prompt(&target, &owner, first.clone(), "first", SHORT_WAIT);
    until_recorded(&receipt, "session/prompt", 1).await;
    let queue = texts("queued", 1);
    let queued = while_time_passes(
        &host,
        &clock,
        Duration::from_millis(50),
        host.queue_in_order(&target, &owner, &queue),
    )
    .await;
    let cancel_sent = cancel(&host, &target, &owner, &first).await;

    // The admission itself: a client would say "queued" by itself when its time is over.
    let during = OperationId::generate();
    let admitted = host
        .runtime
        .provider_supervisor_for_test()
        .expect("the Host has a provider supervisor")
        .prompt(ConversationPromptRequest {
            operation_id: during.clone(),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: owner.clone(),
            approver: owner.clone(),
            prompt: MessageContent::HumanUser {
                text: "during".to_owned().try_into().expect("prompt text"),
            },
            delivery: MessageDelivery::Auto,
        })
        .await
        .expect("the prompt is admitted");
    let sent_before_the_release = recorded(&receipt, "session/prompt");
    release(&receipt);
    let mut answers = Vec::new();
    for prompt in [&queued[0], &during] {
        answers.push(host.wait(prompt).await);
    }
    let sent = prompt_texts(&receipt);
    let (_root, stopped) = host.stop().await;

    assert!(cancel_sent);
    assert_eq!(
        admitted.operation.queue_state,
        Some(ConversationOperationQueueState::QUEUED)
    );
    assert_eq!(sent_before_the_release, 1, "the cancelled turn still runs");
    let ends: Vec<_> = answers.iter().map(completed).collect();
    assert_eq!(
        ends,
        [
            Some(ProviderPromptStopReason::EndTurn),
            Some(ProviderPromptStopReason::EndTurn)
        ],
        "{answers:?}"
    );
    assert_eq!(sent, ["first", "queued-0", "during"]);
    stopped.expect("Host shutdown");
}
