//! A queued API prompt whose turn ends in a permission refusal, through the
//! real client → API → supervisor path, and what that refusal says.

use super::SETTLING_WAIT;
use super::lifecycle_host::{
    LifecycleHost, SHORT_WAIT, conversation_failure, cursor_reactive, human, release,
    until_recorded,
};
use collaboration_protocol::{
    ConversationOperationFailureKind, OperationId, ProviderOperationEffect,
};

/// Oracle: D1 spec R14, C5 and V26 — "a queued API prompt whose turn ends in a
/// permission refusal settles as a refusal, as an unqueued one does".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_api_prompt_permission_refusal_settles_as_refused() {
    // Arrange: a held turn and a queued prompt whose turn requests a
    // permission the managed Router refuses.
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    let host = LifecycleHost::start(cursor_reactive(
        &receipt,
        &["hold-first-prompt", "prompt-directives"],
    ))
    .await;
    let owner = human("permission-owner");
    let target = host.create(&owner).await;
    let _held = host.spawn_prompt(
        &target,
        &owner,
        OperationId::generate(),
        "first",
        SHORT_WAIT,
    );
    until_recorded(&receipt, "session/prompt", 1).await;
    let queued = host
        .queue_in_order_as(&target, &owner, &owner, &["ask-permission".to_owned()])
        .await;
    let queued = queued.first().expect("one queued prompt").clone();

    // Act: the turn ends, the queued prompt runs; then the same prompt unqueued.
    release(&receipt);
    let queued_settled = host.wait(&queued).await;
    let unqueued = OperationId::generate();
    let unqueued_answer = host
        .prompt_as(
            &target,
            &owner,
            &owner,
            unqueued.clone(),
            "ask-permission",
            SETTLING_WAIT,
        )
        .await;
    let unqueued_settled = host.wait(&unqueued).await;
    let (_host_root, stopped) = host.stop().await;

    // Assert: both end as the same permission refusal, with the turn applied.
    let queued_failure = conversation_failure(
        queued_settled
            .as_ref()
            .err()
            .unwrap_or_else(|| panic!("the queued prompt settles refused: {queued_settled:?}")),
    );
    let unqueued_failure =
        conversation_failure(unqueued_settled.as_ref().err().unwrap_or_else(|| {
            panic!("the unqueued prompt settles refused: {unqueued_settled:?}")
        }));
    assert_eq!(
        queued_failure.kind,
        ConversationOperationFailureKind::PermissionRejected,
        "{queued_failure:?}"
    );
    assert_eq!(queued_failure.kind, unqueued_failure.kind);
    assert_eq!(queued_failure.effect, ProviderOperationEffect::Applied);
    assert_eq!(queued_failure.effect, unqueued_failure.effect);
    assert_eq!(queued_failure.message, unqueued_failure.message);
    assert_eq!(
        String::from(queued_failure.message),
        "approvals are not available on this build"
    );
    assert!(unqueued_answer.is_err(), "{unqueued_answer:?}");
    stopped.expect("Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_search_does_not_report_a_router_path_verdict() {
    // Arrange: a session in auto, and a folder outside its working folder.
    let staging = tempfile::tempdir().expect("receipt folder");
    let receipt = staging.path().join("wire.json");
    let outside = std::fs::canonicalize(staging.path())
        .expect("canonical staging folder")
        .join("outside");
    std::fs::create_dir_all(&outside).expect("outside folder");
    let host = LifecycleHost::start(cursor_reactive(&receipt, &["prompt-directives"])).await;
    let owner = human("search-owner");
    let target = host.create(&owner).await;
    let operation = OperationId::generate();

    // Act
    let answered = host
        .prompt(
            &target,
            &owner,
            operation.clone(),
            &format!("ask-search-permission {}", outside.display()),
            SETTLING_WAIT,
        )
        .await;
    let settled = host.wait(&operation).await;
    let (_root, stopped) = host.stop().await;

    // Assert
    assert!(answered.is_err(), "{answered:?}");
    let failure = conversation_failure(
        settled
            .as_ref()
            .err()
            .unwrap_or_else(|| panic!("the search prompt settles refused: {settled:?}")),
    );
    assert_eq!(
        failure.kind,
        ConversationOperationFailureKind::PermissionRejected
    );
    let wire = serde_json::to_value(&failure).expect("failure serializes");
    assert!(wire.get("permissionDenial").is_none());
    assert_eq!(wire["message"], "approvals are not available on this build");
    stopped.expect("Host shutdown");
}
