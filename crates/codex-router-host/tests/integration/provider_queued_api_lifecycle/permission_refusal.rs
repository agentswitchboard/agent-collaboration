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
    let (host_root, stopped) = host.stop().await;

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
    assert_permission_denial_names_the_fetch(
        &queued_failure,
        queued_failure
            .permission_denial
            .as_ref()
            .expect("a permissionDenial on the failure"),
        &std::fs::canonicalize(host_root.path()).expect("canonical Host root"),
    );
    assert_eq!(
        queued_failure.permission_denial,
        unqueued_failure.permission_denial
    );
    assert!(unqueued_answer.is_err(), "{unqueued_answer:?}");
    stopped.expect("Host shutdown");
}

/// Oracle: design 2.2, a search the agent names outside every folder of the
/// session's grant is refused `pathOutsideWorkRoots`, and both the serialized
/// `permissionDenial.paths` and the failure message name that canonical path.
/// The wrong build drops the path, or reports the request without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_outside_the_grant_is_refused_naming_its_path() {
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
    let outside_text = outside.display().to_string();
    assert_eq!(wire["permissionDenial"]["reason"], "pathOutsideWorkRoots");
    assert_eq!(wire["permissionDenial"]["toolKind"], "search");
    assert_eq!(wire["permissionDenial"]["title"], "Search a folder");
    assert_eq!(
        wire["permissionDenial"]["paths"],
        serde_json::json!([outside_text])
    );
    let message = String::from(failure.message);
    assert!(
        message.starts_with(&format!(
            "approvals are not available on this build; permission rejected (pathOutsideWorkRoots) for search (Search a folder): paths=[{outside_text}]; effectiveWorkRoots=["
        )),
        "{message}"
    );
    stopped.expect("Host shutdown");
}

/// Oracle: design 2.2, a `permissionRejected` failure carries why the
/// Router's in-folder allowance did not allow the request, and its message
/// says so: the fixture's fetch is a tool kind the allowance never reads,
/// checked against a grant whose first folder is the session's working
/// folder (the Host root). The rest of the folders depend on which default
/// work roots exist on this computer.
fn assert_permission_denial_names_the_fetch(
    failure: &collaboration_protocol::ConversationOperationFailure,
    denial: &session_event_model::PermissionDenialDetail,
    working_folder: &std::path::Path,
) {
    assert_eq!(
        denial.reason(),
        session_event_model::PermissionDenialReason::UnsupportedToolKind
    );
    assert_eq!(denial.tool_kind(), Some("fetch"));
    assert_eq!(denial.title(), Some("Fetch a page"));
    assert!(denial.paths().is_empty(), "{denial:?}");
    assert_eq!(
        denial.effective_work_roots().first().map(String::as_str),
        Some(working_folder.to_string_lossy().as_ref()),
        "{denial:?}"
    );
    let message = String::from(failure.message.clone());
    assert_eq!(
        message,
        format!("approvals are not available on this build; {denial}")
    );
    assert!(
        message.starts_with(
            "approvals are not available on this build; permission rejected (unsupportedToolKind) for fetch (Fetch a page): paths=[]; effectiveWorkRoots=["
        ),
        "{message}"
    );
}
