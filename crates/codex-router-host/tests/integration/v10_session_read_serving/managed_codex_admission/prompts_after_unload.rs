//! A helper that gets a prompt now and then: between two of them nobody is connected to its
//! thread, so Codex unloads it and forgets its tool servers (T-0317).
use super::personal_plain_set::PLAIN;
use super::reloaded_thread::{
    Created, RunningBridge, assert_has_our_set_once, lead_with_token, stop,
};
use super::*;
use collaboration_client::{ConversationPromptInput, NativeObservation};
use collaboration_protocol::{
    ConversationOperationShowRequest, ProviderOperationEffect, ProviderOperationStage,
    ProviderReconciliationState,
};
use serde_json::Value;

fn write_plain_settings(stack: &ManagedCodexStack) {
    let codex_home = stack.enrolled.root().join("codex");
    std::fs::create_dir_all(&codex_home).expect("Codex home");
    std::fs::write(codex_home.join("config.toml"), PLAIN).expect("settings");
}

/// The words that the caller reads.
fn said(refused: ConversationClientError) -> String {
    let ConversationClientError::Codex(refused) = refused else {
        panic!("another refusal: {refused:?}");
    };
    refused.into_parts().0.message
}

const CODEXS_REASON: &str = "the session was not opened, because the Router cannot give it its tools: required MCP servers failed to initialize: router-session: handshaking with MCP server failed: connection closed: initialize response";

async fn prompt(stack: &ManagedCodexStack, session: &Created) {
    let ended = try_prompt(stack, session).await;
    assert!(
        matches!(ended, Ok(ConversationOperationResult::Completed { .. })),
        "{ended:?}"
    );
}

/// `conversation prompt` by the Lead, on a connection of its own.
async fn try_prompt(
    stack: &ManagedCodexStack,
    session: &Created,
) -> Result<ConversationOperationResult, ConversationClientError> {
    let access =
        CollaborationAccess::api_with_bearer_token(&stack.service, session.lead_token.clone());
    ConversationClient::connect(&access, &session.target.endpoint)
        .await
        .expect("Codex endpoint")
        .prompt(
            ConversationPromptInput {
                operation_id: None,
                target: session.target.clone(),
                working_directory: Some(stack.workspace.clone()),
                requested_by: session.lead.clone().into(),
                approver: None,
                message: PublicPromptContent::Agent {
                    sender: session.lead.clone(),
                    text: "go on".to_owned().try_into().expect("text"),
                },
                effort: None,
                generation: None,
                delivery: collaboration_protocol::MessageDelivery::default(),
            },
            CALL_BUDGET,
            CancellationToken::new(),
        )
        .await
}

fn configs_of_turns(stack: &ManagedCodexStack) -> Vec<Value> {
    let turns = stack.native.turns();
    turns
        .into_iter()
        .map(|(thread, config)| {
            assert_eq!(thread, FIRST_MANAGED_CHAT);
            config
        })
        .collect()
}

#[tokio::test]
async fn a_helper_has_the_routers_tools_at_every_prompt() {
    let stack = ManagedCodexStack::start().await;
    write_plain_settings(&stack);
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;

    for _ in 0..3 {
        prompt(&stack, &session).await;
        stack.native.unloaded(FIRST_MANAGED_CHAT).await;
    }

    let turns = configs_of_turns(&stack);
    assert_eq!(turns.len(), 3);
    turns.iter().for_each(assert_has_our_set_once);
    stop(stack, runtime).await;
}

/// Who only watches a session can be the first to load its thread. It is loaded with its tools
/// then too, because the next prompt finds it loaded and cannot change them.
#[tokio::test]
async fn a_thread_that_a_watcher_loaded_has_the_routers_tools_at_the_next_prompt() {
    let stack = ManagedCodexStack::start().await;
    write_plain_settings(&stack);
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    prompt(&stack, &session).await;
    stack.native.unloaded(FIRST_MANAGED_CHAT).await;
    let access =
        CollaborationAccess::api_with_bearer_token(&stack.service, session.lead_token.clone());

    let watcher = NativeObservation::attach(&access, session.target.clone())
        .await
        .expect("the session is watched");
    prompt(&stack, &session).await;

    let turns = configs_of_turns(&stack);
    assert_eq!(turns.len(), 2);
    turns.iter().for_each(assert_has_our_set_once);
    drop(watcher);
    // The person's own chat is watched with nothing new; the fixture checks the request.
    let own_chat = NativeObservation::attach(&access, session.lead.clone())
        .await
        .expect("the person's chat is watched");
    drop(own_chat);
    stop(stack, runtime).await;
}

/// Without its bridge the Router can give a thread no tools. It says so instead of loading the
/// thread without them.
#[tokio::test]
async fn a_load_without_the_bridge_is_refused_with_its_reason() {
    let stack = ManagedCodexStack::start().await;
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    prompt(&stack, &session).await;
    runtime.shutdown().await.expect("first Host shutdown");
    let runtime = stack.start_host_with(None).await;
    let before = stack.native.requests().await.len();
    let access =
        CollaborationAccess::api_with_bearer_token(&stack.service, session.lead_token.clone());

    let refused = ConversationClient::connect(&access, &session.target.endpoint)
        .await
        .expect("Codex endpoint")
        .load(
            ConversationLoadInput {
                operation_id: None,
                target: session.target.clone(),
                working_directory: stack.workspace.clone(),
                requested_by: session.lead.clone().into(),
                approver: None,
                access: RouterAccess::WorkspaceWrite,
                generation: None,
            },
            CALL_BUDGET,
        )
        .await
        .expect_err("the session cannot have its tools");
    let watcher = NativeObservation::attach(&access, session.target.clone()).await;

    assert_eq!(
        said(refused),
        "the session was not opened, because the Router cannot give it its tools: Router stdio bridge unavailable"
    );
    assert!(
        watcher.is_err(),
        "a watcher loaded the thread without tools"
    );
    let requests = stack.native.requests().await;
    assert!(
        requests[before..]
            .iter()
            .all(|request| request["method"] != "thread/resume")
    );
    stop(stack, runtime).await;
}

/// A bridge that does not start: Codex refuses the thread, because the servers are required. The
/// caller reads why, and nothing of it is in the way once the bridge starts.
#[tokio::test]
async fn a_refused_create_and_a_refused_prompt_say_why_and_the_next_ones_work() {
    let stack = ManagedCodexStack::start().await;
    write_plain_settings(&stack);
    let runtime = stack.start_host().await;
    let (lead, token) = lead_with_token(&stack, &runtime).await;
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token.clone());

    stack.native.refuse_threads(true);
    let refused = ConversationClient::connect(&access, &lead.endpoint)
        .await
        .expect("Codex endpoint")
        .create(
            create_input(&lead, &stack.workspace, CREATE_REFUSED),
            CALL_BUDGET,
        )
        .await
        .expect_err("the session cannot have its tools");
    let refused = format!("{refused:?}");
    assert!(refused.contains(CODEXS_REASON), "{refused}");
    let recorded =
        CollaborationClient::connect_fixture(&stack.service, "show", stack.clock.clone())
            .await
            .expect("session API")
            .with_bearer_token(token.clone())
            .show_provider_conversation_operation(ConversationOperationShowRequest {
                operation_id: CREATE_REFUSED.to_owned().try_into().expect("operation"),
            })
            .await
            .expect("the refused create is kept");
    assert_eq!(recorded.stage, ProviderOperationStage::Terminal);
    assert_eq!(recorded.effect, ProviderOperationEffect::None);
    assert_eq!(
        recorded.reconciliation,
        ProviderReconciliationState::NotReconcilable
    );
    stack.native.refuse_threads(false);
    let session = Created::by(&stack, lead, token, CREATE_FIRST).await;
    prompt(&stack, &session).await;
    stack.native.unloaded(FIRST_MANAGED_CHAT).await;

    stack.native.refuse_threads(true);
    let refused = try_prompt(&stack, &session)
        .await
        .expect_err("the thread cannot have its tools");
    assert_eq!(said(refused), CODEXS_REASON);
    stack.native.refuse_threads(false);
    prompt(&stack, &session).await;

    let turns = configs_of_turns(&stack);
    assert_eq!(turns.len(), 2, "nothing ran without the tools");
    turns.iter().for_each(assert_has_our_set_once);
    stop(stack, runtime).await;
}

/// A Host that starts has no credential for a closed session. Who watches the session gives it
/// none and does not load its thread; once open again it has its tools at the next prompt.
#[tokio::test]
async fn a_watcher_gives_a_closed_session_no_credential_and_does_not_load_it() {
    let stack = ManagedCodexStack::start().await;
    write_plain_settings(&stack);
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    prompt(&stack, &session).await;
    session.close(&stack).await;
    runtime.shutdown().await.expect("first Host shutdown");
    let runtime = stack.start_host().await;
    assert_eq!(session.credential(&stack), None);
    let before = stack.native.requests().await.len();
    let access =
        CollaborationAccess::api_with_bearer_token(&stack.service, session.lead_token.clone());

    let watcher = NativeObservation::attach(&access, session.target.clone()).await;

    assert!(watcher.is_err(), "a closed session was loaded");
    assert_eq!(session.credential(&stack), None);
    let requests = stack.native.requests().await;
    assert!(
        requests[before..]
            .iter()
            .all(|request| request["method"] != "thread/resume")
    );
    session.reopen(&stack).await;
    prompt(&stack, &session).await;
    assert_has_our_set_once(&configs_of_turns(&stack)[1]);
    stop(stack, runtime).await;
}

/// Codex drops the thread of a closed session with its bridges. The next load starts new ones,
/// which call with the credential that the session still has.
#[tokio::test]
async fn a_session_reopened_after_codex_dropped_its_thread_has_bridges_that_call() {
    let stack = ManagedCodexStack::start().await;
    write_plain_settings(&stack);
    let runtime = stack.start_host().await;
    let session = Created::by_a_lead(&stack, &runtime).await;
    prompt(&stack, &session).await;
    let first_day = session.credential(&stack);
    assert!(first_day.is_some());

    session.close(&stack).await;
    stack.native.unloaded(FIRST_MANAGED_CHAT).await;
    session.reopen(&stack).await;
    prompt(&stack, &session).await;

    assert_eq!(session.credential(&stack), first_day);
    let server = &configs_of_turns(&stack)[1]["mcp_servers"]["router-workspace"];
    let mut bridge = RunningBridge::start(&stack, server).await;
    let listed = bridge.list_workspaces().await;
    assert!(listed.to_string().contains(SESSION_WORKSPACE), "{listed}");
    bridge.stop().await;
    stop(stack, runtime).await;
}
