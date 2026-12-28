//! A prompt to an open session that is not loaded loads it first (T-0284).
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A Host or fixture that does not do its part must fail its test."
)]

use super::lifecycle_host::{
    HostRoot, LifecycleHost, SETTLE_SECONDS, SHORT_WAIT, conversation_failure, cursor_reactive,
    human, private_root, prompt_texts, recorded, until_recorded,
};
use super::{SETTLING_WAIT, completed, not_sent_reason};
use codex_router_host::{HostCoordinationPaths, HostInstance};
use collaboration_client::{ConversationClientError, ConversationOperationResult};
use collaboration_protocol::{
    ConversationCancelRequest, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationQueueState, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationReopenRequest, MessageDelivery, OperationId,
    ProviderIdentity, ProviderOperationEffect, ProviderOperationStage, ProviderPromptStopReason,
    SessionRef,
};
use node_test_fixture::release_fixture;
use std::path::{Path, PathBuf};

const LOAD: &str = "session/load";
const HARD_STOP_EXIT: i32 = 73;
const CHILD_ROOT: &str = "T0284_CHILD_ROOT";
const CHILD_RECEIPT: &str = "T0284_CHILD_RECEIPT";
const CHILD_RECORD: &str = "T0284_CHILD_RECORD";

pub(super) async fn close(host: &LifecycleHost, target: &SessionRef, owner: &ProviderIdentity) {
    let operation = OperationId::generate();
    host.close(target, owner, operation.clone())
        .await
        .expect("close admitted");
    host.wait(&operation).await.expect("the session is closed");
}

pub(super) async fn reopen(host: &LifecycleHost, target: &SessionRef, owner: &ProviderIdentity) {
    let operation = OperationId::generate();
    host.client
        .reopen_provider_conversation(ConversationReopenRequest {
            operation_id: operation.clone(),
            target: target.clone(),
            generation: None,
            requested_by: owner.clone(),
            approver: owner.clone(),
        })
        .await
        .expect("reopen admitted");
    host.wait(&operation)
        .await
        .expect("the session is open again");
}

pub(super) async fn cancel(
    host: &LifecycleHost,
    target: &SessionRef,
    owner: &ProviderIdentity,
    prompt: &OperationId,
) -> bool {
    let operation = OperationId::generate();
    let admitted = crate::provider_conversation_submission::submit_provider_cancel(
        &host.client,
        ConversationCancelRequest {
            operation_id: operation.clone(),
            target_operation_id: prompt.clone(),
            target: target.clone(),
            generation: None,
            requested_by: owner.clone(),
            approver: owner.clone(),
        },
    )
    .await;
    admitted.is_ok()
        && matches!(
            host.wait(&operation).await,
            Ok(collaboration_protocol::ConversationOperationWaitResult {
                output: ConversationOperationWaitOutput::Available {
                    settlement: ConversationOperationSettlement::CancelRequested { .. }
                },
                ..
            })
        )
}

fn refusal(
    answer: Result<ConversationOperationResult, ConversationClientError>,
) -> ConversationOperationFailure {
    match answer {
        Err(ConversationClientError::Client(error)) => conversation_failure(&error),
        other => panic!("the prompt is refused: {other:?}"),
    }
}

/// A session that the Router knows and its new program does not have loaded: a Host that was
/// stopped and started again. The first Host's receipt is not the one that is returned.
async fn unloaded_session(
    folder: &Path,
    behaviours: &[&str],
) -> (LifecycleHost, SessionRef, ProviderIdentity, PathBuf) {
    let owner = human("prompt-load-owner");
    let host = LifecycleHost::start(cursor_reactive(&folder.join("before.json"), &[])).await;
    let target = host.create(&owner).await;
    let (root, stopped) = host.stop().await;
    stopped.expect("first Host shutdown");
    let receipt = folder.join("wire.json");
    let host = LifecycleHost::start_in(root, cursor_reactive(&receipt, behaviours)).await;
    (host, target, owner, receipt)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_prompt_is_enough_after_a_reopen_and_after_a_restart() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let first = staging.path().join("first.json");
    let host = LifecycleHost::start(cursor_reactive(&first, &["advertise-close"])).await;
    let owner = human("prompt-load-owner");
    let target = host.create(&owner).await;
    close(&host, &target, &owner).await;
    let closed = refusal(
        host.prompt(
            &target,
            &owner,
            OperationId::generate(),
            "closed",
            SETTLING_WAIT,
        )
        .await,
    );
    let loads_while_closed = recorded(&first, LOAD);
    reopen(&host, &target, &owner).await;
    let loads_after_reopen = recorded(&first, LOAD);

    let reopened = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, reopened.clone(), "reopened", SETTLING_WAIT)
        .await;
    let after_reopen = host.wait(&reopened).await;
    let (root, stopped) = host.stop().await;
    let second = staging.path().join("second.json");
    let host = LifecycleHost::start_in(root, cursor_reactive(&second, &[])).await;
    let restarted = OperationId::generate();
    let _answer = host
        .prompt(
            &target,
            &owner,
            restarted.clone(),
            "restarted",
            SETTLING_WAIT,
        )
        .await;
    let after_restart = host.wait(&restarted).await;
    let again = host
        .prompt(&target, &owner, restarted, "restarted", SETTLING_WAIT)
        .await;
    let (_root, second_stopped) = host.stop().await;

    assert_eq!(closed.kind, ConversationOperationFailureKind::SessionClosed);
    assert_eq!(loads_while_closed, 0, "a closed session is not loaded");
    assert_eq!(loads_after_reopen, 0, "a reopen loads nothing by itself");
    assert_eq!(
        completed(&after_reopen),
        Some(ProviderPromptStopReason::EndTurn),
        "{after_reopen:?}"
    );
    assert_eq!(recorded(&first, LOAD), 1);
    assert_eq!(prompt_texts(&first), ["reopened"]);
    assert_eq!(
        completed(&after_restart),
        Some(ProviderPromptStopReason::EndTurn),
        "{after_restart:?}"
    );
    assert!(again.is_ok(), "the same ID answers again: {again:?}");
    assert_eq!(recorded(&second, LOAD), 1);
    assert_eq!(
        prompt_texts(&second),
        ["restarted"],
        "the same ID is sent once"
    );
    stopped.expect("first Host shutdown");
    second_stopped.expect("second Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompts_wait_for_one_load_keep_their_order_and_can_be_cancelled() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) = unloaded_session(staging.path(), &["hold-load"]).await;
    let waiting = host
        .queue_in_order(
            &target,
            &owner,
            &["one".to_owned(), "two".to_owned(), "three".to_owned()],
        )
        .await;
    until_recorded(&receipt, LOAD, 1).await;
    let [one, two, three] = waiting.as_slice() else {
        panic!("three prompts wait");
    };
    let shown = host
        .show(one)
        .await
        .expect("the waiting prompt is on record");

    // The same ID while it waits, then a cancel of the one in the middle.
    let _again = host
        .queue(&target, &owner, one.clone(), "one", SHORT_WAIT)
        .await;
    assert!(cancel(&host, &target, &owner, two).await, "cancel settles");
    let cancelled = host.wait(two).await;
    let sent_before_load = prompt_texts(&receipt);
    release_fixture(&receipt, ".release-load").expect("the load ends");
    let first = host.wait(one).await;
    let third = host.wait(three).await;
    let late_cancel = cancel(&host, &target, &owner, one).await;
    let (_root, stopped) = host.stop().await;

    assert_eq!(shown.stage, ProviderOperationStage::Admitted, "{shown:?}");
    assert_eq!(shown.effect, ProviderOperationEffect::None, "{shown:?}");
    assert_eq!(
        not_sent_reason(&cancelled),
        Some((
            "cancelled before sending".to_owned(),
            ProviderOperationEffect::None
        ))
    );
    assert!(sent_before_load.is_empty(), "{sent_before_load:?}");
    assert_eq!(completed(&first), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(completed(&third), Some(ProviderPromptStopReason::EndTurn));
    assert!(!late_cancel, "a cancel of a finished prompt is refused");
    assert_eq!(prompt_texts(&receipt), ["one", "three"]);
    assert_eq!(recorded(&receipt, LOAD), 1, "one load for all of them");
    stopped.expect("Host shutdown");
}

/// The prompt that asked for the load is cancelled. The load goes on, and the next prompt waits
/// for its end instead of starting another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_of_the_first_prompt_leaves_its_load_to_the_second() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) = unloaded_session(staging.path(), &["hold-load"]).await;
    let waiting = host
        .queue_in_order(&target, &owner, &["first".to_owned(), "second".to_owned()])
        .await;
    until_recorded(&receipt, LOAD, 1).await;
    let [first, second] = waiting.as_slice() else {
        panic!("two prompts wait");
    };

    assert!(
        cancel(&host, &target, &owner, first).await,
        "cancel settles"
    );
    let cancelled = host.wait(first).await;
    let still_waits = host.show(second).await.expect("the second is on record");
    release_fixture(&receipt, ".release-load").expect("the load ends");
    let sent = host.wait(second).await;
    let (_root, stopped) = host.stop().await;

    assert_eq!(
        not_sent_reason(&cancelled),
        Some((
            "cancelled before sending".to_owned(),
            ProviderOperationEffect::None
        ))
    );
    assert_eq!(still_waits.stage, ProviderOperationStage::Admitted);
    assert_eq!(
        still_waits.queue_state,
        Some(ConversationOperationQueueState::RouterQueued)
    );
    assert!(still_waits.input_id.is_some(), "{still_waits:?}");
    assert_eq!(completed(&sent), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(prompt_texts(&receipt), ["second"]);
    assert_eq!(recorded(&receipt, LOAD), 1, "no second load");
    stopped.expect("Host shutdown");
}

/// A close ends every prompt that waits, at once. None of them is sent when the session is
/// opened again; a prompt that comes after that is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_ends_all_waiting_prompts_and_a_reopen_sends_none_of_them() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) =
        unloaded_session(staging.path(), &["hold-load", "advertise-close"]).await;
    let waiting = host
        .queue_in_order(&target, &owner, &["one".to_owned(), "two".to_owned()])
        .await;
    until_recorded(&receipt, LOAD, 1).await;
    let closing = OperationId::generate();
    host.close(&target, &owner, closing.clone())
        .await
        .expect("close admitted");

    // Both answer before the load ends: nothing has released it yet.
    let mut ends = Vec::new();
    for operation in &waiting {
        let ended = host.wait(operation).await;
        ends.push(conversation_failure(&ended.expect_err("it is not sent")));
    }
    release_fixture(&receipt, ".release-load").expect("the load ends");
    let _closed = host.wait(&closing).await;
    reopen(&host, &target, &owner).await;
    let after = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, after.clone(), "after", SETTLING_WAIT)
        .await;
    let sent = host.wait(&after).await;
    let (_root, stopped) = host.stop().await;

    for end in ends {
        assert_eq!(end.kind, ConversationOperationFailureKind::SessionClosed);
        assert_eq!(end.effect, ProviderOperationEffect::None);
        assert_eq!(String::from(end.message), "not sent: session closed");
    }
    assert_eq!(completed(&sent), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(prompt_texts(&receipt), ["after"]);
    stopped.expect("Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_load_ends_the_prompt_with_its_reason_and_the_next_one_tries_again() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) = unloaded_session(staging.path(), &["refuse-load"]).await;
    let refuse = staging.path().join("wire.json.refuse-load");
    std::fs::write(&refuse, b"").expect("loads are refused");

    let failed = OperationId::generate();
    let answer = refusal(
        host.prompt(&target, &owner, failed.clone(), "refused", SETTLING_WAIT)
            .await,
    );
    let stored = host.show(&failed).await.expect("the refusal is on record");
    std::fs::remove_file(&refuse).expect("loads work");
    let next = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, next.clone(), "next", SETTLING_WAIT)
        .await;
    let sent = host.wait(&next).await;
    let (_root, stopped) = host.stop().await;

    assert_eq!(answer.effect, ProviderOperationEffect::None);
    let reason = String::from(answer.message);
    assert!(
        reason.starts_with("the provider refused to restore this session"),
        "{reason}"
    );
    assert_eq!(stored.stage, ProviderOperationStage::Terminal);
    assert_eq!(stored.effect, ProviderOperationEffect::None);
    assert_eq!(completed(&sent), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(prompt_texts(&receipt), ["next"]);
    assert_eq!(recorded(&receipt, LOAD), 2);
    stopped.expect("Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_during_the_load_refuses_the_prompt_that_waits() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) =
        unloaded_session(staging.path(), &["hold-load", "advertise-close"]).await;
    let waiting = OperationId::generate();
    let _call = host.spawn_prompt(&target, &owner, waiting.clone(), "never", SHORT_WAIT);
    until_recorded(&receipt, LOAD, 1).await;
    let closing = OperationId::generate();
    host.close(&target, &owner, closing.clone())
        .await
        .expect("close admitted");
    release_fixture(&receipt, ".release-load").expect("the load ends");
    let _closed = host.wait(&closing).await;
    let ended = host.wait(&waiting).await;
    let (_root, stopped) = host.stop().await;

    let failure = conversation_failure(&ended.expect_err("the prompt is not sent"));
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::SessionClosed
    );
    let reason = String::from(failure.message);
    assert!(reason.contains("clos"), "{reason}");
    assert!(prompt_texts(&receipt).is_empty());
    stopped.expect("Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_never_loads_the_session() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) =
        unloaded_session(staging.path(), &["advertise-steering"]).await;

    let answer = host
        .spawn_prompt_as(
            &target,
            (&owner, &owner),
            OperationId::generate(),
            "steer",
            SETTLING_WAIT,
            MessageDelivery::Steer,
        )
        .await
        .expect("steer task");
    let (_root, stopped) = host.stop().await;

    let failure = refusal(answer);
    assert_eq!(failure.kind, ConversationOperationFailureKind::NoActiveTurn);
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(
        String::from(failure.message),
        "the session is not loaded, so there is no turn to steer; send a prompt, or use auto"
    );
    assert_eq!(recorded(&receipt, LOAD), 0);
    assert!(prompt_texts(&receipt).is_empty());
    stopped.expect("Host shutdown");
}

/// A Router that dies during the load leaves a prompt that was admitted and never sent. It
/// holds nothing back, and its own ID sends nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_router_that_stops_during_the_load_blocks_no_later_prompt() {
    let root = private_root();
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    let record = staging.path().join("child.json");
    let module = module_path!();
    let module = module.split_once("::").map_or(module, |(_, path)| path);
    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .arg("--exact")
        .arg(format!("{module}::hard_stop_child_dies_during_the_load"))
        .arg("--nocapture")
        .env(CHILD_ROOT, root.path())
        .env(CHILD_RECEIPT, &receipt)
        .env(CHILD_RECORD, &record)
        .status()
        .expect("child test runs");
    // The child's own signal; a selector that matched nothing exits 0.
    assert_eq!(status.code(), Some(HARD_STOP_EXIT));
    let (target, waiting): (SessionRef, OperationId) =
        serde_json::from_slice(&std::fs::read(&record).expect("child record"))
            .expect("the child's session and prompt");
    HostInstance::acquire(HostCoordinationPaths::new(
        root.path().join("operator.sock"),
        root.path().join("host.lock"),
    ))
    .expect("singleton")
    .clear_stale_endpoint_sockets(root.path())
    .await
    .expect("stale endpoint sockets cleared");
    let after = staging.path().join("after.json");
    let host = LifecycleHost::start_in(root, cursor_reactive(&after, &[])).await;
    let owner = human("prompt-load-owner");

    let shown = host.show(&waiting).await.expect("the prompt is on record");
    let _same_id = host
        .prompt(&target, &owner, waiting, "waits", SHORT_WAIT)
        .await;
    let later = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, later.clone(), "later", SETTLING_WAIT)
        .await;
    let sent = host.wait(&later).await;
    let (_root, stopped) = host.stop().await;

    assert_eq!(shown.stage, ProviderOperationStage::Admitted, "{shown:?}");
    assert_eq!(shown.effect, ProviderOperationEffect::None, "{shown:?}");
    assert_eq!(completed(&sent), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(prompt_texts(&after), ["later"]);
    stopped.expect("Host shutdown");
}

/// The child half of the case above: it runs only when the parent set its root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hard_stop_child_dies_during_the_load() {
    let Ok(root) = std::env::var(CHILD_ROOT) else {
        return;
    };
    let receipt = PathBuf::from(std::env::var(CHILD_RECEIPT).expect("child receipt"));
    let record = PathBuf::from(std::env::var(CHILD_RECORD).expect("child record"));
    let host = LifecycleHost::start_on(
        HostRoot::Borrowed(PathBuf::from(root)),
        cursor_reactive(&receipt, &["hold-load", "advertise-close"]),
        super::lifecycle_host::CURSOR_ENDPOINT,
    )
    .await;
    let owner = human("prompt-load-owner");
    let target = host.create(&owner).await;
    close(&host, &target, &owner).await;
    reopen(&host, &target, &owner).await;
    let waiting = OperationId::generate();
    let _call = host.spawn_prompt(&target, &owner, waiting.clone(), "waits", SHORT_WAIT);
    host.until_router_queued(&waiting).await;
    until_recorded(&receipt, LOAD, 1).await;
    std::fs::write(
        &record,
        serde_json::to_vec(&(target, waiting)).expect("child record"),
    )
    .expect("child record");
    // No shutdown and no destructors.
    std::process::exit(HARD_STOP_EXIT);
}

/// A Router that is stopped properly during the load ends the prompt as not sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clean_stop_during_the_load_ends_the_prompt_not_sent() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let (host, target, owner, receipt) = unloaded_session(staging.path(), &["hold-load"]).await;
    let waiting = OperationId::generate();
    let _call = host.spawn_prompt(&target, &owner, waiting.clone(), "waits", SHORT_WAIT);
    until_recorded(&receipt, LOAD, 1).await;

    let (root, stopped) = host.stop().await;
    let after = staging.path().join("after.json");
    let host = LifecycleHost::start_in(root, cursor_reactive(&after, &[])).await;
    let shown = host.wait_once(&waiting, SETTLE_SECONDS).await;
    let later = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, later.clone(), "later", SETTLING_WAIT)
        .await;
    let sent = host.wait(&later).await;
    let (_root, after_stopped) = host.stop().await;

    stopped.expect("the stop waits for no load");
    let shown = shown.expect("the prompt is on record").operation;
    assert_eq!(shown.stage, ProviderOperationStage::Terminal, "{shown:?}");
    assert_eq!(shown.effect, ProviderOperationEffect::None, "{shown:?}");
    assert_eq!(completed(&sent), Some(ProviderPromptStopReason::EndTurn));
    assert_eq!(prompt_texts(&after), ["later"]);
    after_stopped.expect("second Host shutdown");
}
