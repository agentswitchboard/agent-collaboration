//! Real Host API, authenticated request, Central registration and both durable
//! stores. NativeFixture records the app-server requests at the WebSocket.
use super::*;
use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationReopenRequest, OperationId, ProviderOperationEffect,
};
use fleet_identity_protocol::{
    AttachmentGeneration, EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
};
use router_clock::RuntimeClock as _;
use switchboard_message_system::CentralWorkOutcome;
use switchboard_session_store_contracts::{ProviderSessionRecord, SessionDesiredState};

async fn fork_session(
    stack: &ManagedCodexStack,
    lead: &SessionRef,
    operation: &str,
    source: &SessionRef,
) -> SessionRef {
    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("interactive file")
        .expect("interactive bearer");
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token);
    let mut input = create_input(lead, &stack.workspace, operation);
    input.fork = Some(source.session_id.clone());
    input.model = None;
    input.effort = None;
    let before_fork = stack.native.requests().await.len();
    let created = ConversationClient::connect(&access, &lead.endpoint)
        .await
        .expect("Codex endpoint")
        .create(input, CALL_BUDGET)
        .await
        .expect("Codex creation");
    let ConversationCreateOutcome::Created { target, .. } = created else {
        panic!("create did not settle: {created:?}")
    };
    let wire = stack.native.requests().await;
    let mut before_dispatch = wire
        .iter()
        .skip(before_fork)
        .take_while(|frame| frame["method"] != "thread/fork");
    assert!(
        before_dispatch.any(|frame| frame["method"] == "thread/read"
            && frame["params"]["threadId"] == FIRST_MANAGED_CHAT
            && frame["params"]["includeTurns"] == false),
        "the fork should inherit settings by reading the source, without a resume"
    );
    stack.assert_registered(&target).await;
    assert_eq!(
        read_record(stack, &target).await.desired_state,
        SessionDesiredState::Open
    );
    assert_eq!(central_state(stack, &target).await, "active");
    target
}

async fn read_record(stack: &ManagedCodexStack, target: &SessionRef) -> ProviderSessionRecord {
    let mut store = ProviderOperationStore::open(&stack.service.join("provider-operations.sqlite"))
        .await
        .expect("readable store");
    let record = store
        .session_record(target)
        .await
        .expect("read session")
        .expect("session history retained");
    store.close().await.expect("close reader");
    record
}

async fn central_state(stack: &ManagedCodexStack, target: &SessionRef) -> String {
    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .expect("Central");
    let result = central.runtime().statement_host().read(Statement {
        sql: "SELECT session_state FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?",
        args: vec![
            SqlValue::Text(stack.enrolled.address.machine_id.to_string()),
            SqlValue::Text(String::from(target.session_id.clone())),
        ],
    }).await.expect("Central read");
    let [row] = result.rows.as_slice() else {
        panic!("one session per address")
    };
    let [SqlValue::Text(state)] = row.as_slice() else {
        panic!("missing session state")
    };
    state.clone()
}

async fn archive(stack: &ManagedCodexStack, runtime: &CollaborationRuntime, target: &SessionRef) {
    let Some(ProviderRegistrationState::Registered { binding, .. }) =
        stack.registration(target).await
    else {
        panic!("registered before archive")
    };
    let registrar = runtime.registration_for_test().expect("Host registration");
    let calls = registrar.central_calls();
    let link = calls.registered_link().expect("registered link");
    let reply = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: binding.central_session_id,
                    attachment_generation: AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            stack.clock.monotonic_now().after(CALL_BUDGET),
        )
        .await;
    assert!(matches!(
        reply,
        CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { .. })
    ));
    // A stale Mac attempting to reopen learns the sealed ending from Central.
    let owner =
        CollaborationClient::connect_fixture(&stack.service, "archive-check", stack.clock.clone())
            .await
            .expect("owner socket");
    let caller = collaboration_protocol::ProviderIdentity::try_human("fixture-owner".to_owned())
        .expect("owner");
    let refused = owner
        .reopen_provider_conversation(ConversationReopenRequest {
            target: target.clone(),
            operation_id: OperationId::generate(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .expect_err("archive must prevent reopen");
    assert!(
        refused.conversation_failure().is_some_and(
            |failure| failure.kind == ConversationOperationFailureKind::SessionArchived
        ),
        "{refused:?}"
    );
    assert_eq!(central_state(stack, target).await, "ended");
    assert_eq!(
        read_record(stack, target).await.desired_state,
        SessionDesiredState::Archived
    );
}

#[tokio::test]
async fn saved_session_fork_keeps_closed_and_archived_codex_originals_unchanged_across_restart() {
    let stack = ManagedCodexStack::start().await;
    stack.registration_hold.release.cancel();
    let runtime = stack.start_host().await;
    let (lead, _) = admit_lead(&stack, &runtime).await;

    let token = InteractiveSessionTokenFiles::new(stack.enrolled.root())
        .read(INTERACTIVE_LEAD)
        .expect("interactive file")
        .expect("interactive bearer");
    let access = CollaborationAccess::api_with_bearer_token(&stack.service, token.clone());
    let outcome = ConversationClient::create_and_prompt(
        &access,
        ConversationCreatePromptInput {
            create: create_input(&lead, &stack.workspace, CREATE_FIRST),
            prompt_operation_id: None,
            message: PublicPromptContent::Agent {
                sender: lead.clone(),
                text: "materialize fork history"
                    .to_owned()
                    .try_into()
                    .expect("text"),
            },
            prompt_effort: None,
        },
        CALL_BUDGET,
        CancellationToken::new(),
    )
    .await
    .expect("materialize Codex source");
    let ConversationCreatePromptOutcome::Prompt { prompt, .. } = outcome else {
        panic!("first prompt missing")
    };
    let ConversationOperationResult::Completed { target: source, .. } = *prompt else {
        panic!("first prompt incomplete")
    };
    assert_eq!(String::from(source.session_id.clone()), FIRST_MANAGED_CHAT);
    let before = stack.native.requests().await.len();
    let parent =
        CollaborationClient::connect_fixture(&stack.service, "fork-control", stack.clock.clone())
            .await
            .expect("session API")
            .with_bearer_token(token);
    let submitted = parent
        .close_provider_conversation(ConversationCloseRequest {
            operation_id: OperationId::generate(),
            target: source.clone(),
            generation: None,
            requested_by: lead.clone().into(),
            approver: lead.clone().into(),
        })
        .await
        .expect("the same-Mac parent closes its own child");
    assert_eq!(submitted.operation.effect, ProviderOperationEffect::Applied);
    drop(parent);
    let closed = read_record(&stack, &source).await;
    assert!(matches!(
        closed.desired_state,
        SessionDesiredState::Closed { .. }
    ));
    assert_eq!(central_state(&stack, &source).await, "closed");

    let child = fork_session(&stack, &lead, CREATE_SECOND, &source).await;
    assert_ne!(child, source);
    assert_eq!(read_record(&stack, &source).await, closed);
    assert_eq!(central_state(&stack, &source).await, "closed");
    runtime
        .shutdown()
        .await
        .expect("shutdown with closed source");
    let restarted = stack.start_host().await;
    assert_eq!(read_record(&stack, &source).await, closed);
    assert_eq!(central_state(&stack, &source).await, "closed");
    assert_eq!(
        read_record(&stack, &child).await.desired_state,
        SessionDesiredState::Open
    );

    archive(&stack, &restarted, &source).await;
    let archived = read_record(&stack, &source).await;
    let other = fork_session(&stack, &lead, CREATE_DEPTH_TWO, &source).await;
    assert_ne!(other, source);
    assert_ne!(other, child);
    assert_eq!(read_record(&stack, &source).await, archived);
    assert_eq!(central_state(&stack, &source).await, "ended");
    restarted
        .shutdown()
        .await
        .expect("shutdown with archived source");
    let final_host = stack.start_host().await;
    assert_eq!(read_record(&stack, &source).await, archived);
    assert_eq!(central_state(&stack, &source).await, "ended");
    for fork in [&child, &other] {
        assert_eq!(
            read_record(&stack, fork).await.desired_state,
            SessionDesiredState::Open
        );
        assert_eq!(central_state(&stack, fork).await, "active");
    }
    let wire = stack.native.requests().await;
    let writes: Vec<_> = wire
        .iter()
        .skip(before)
        .filter_map(|row| row["method"].as_str())
        .filter(|method| {
            matches!(
                *method,
                "thread/start" | "thread/fork" | "thread/resume" | "turn/start"
            )
        })
        .collect();
    assert_eq!(writes, ["thread/fork", "thread/fork"]);
    final_host.shutdown().await.expect("final shutdown");
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}
