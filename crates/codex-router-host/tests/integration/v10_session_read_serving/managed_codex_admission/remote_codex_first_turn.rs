//! The app's first turn must use the live thread created by the target Mac.
#![cfg(test)]
use super::{CREATE_FIRST, FIRST_MANAGED_CHAT, ManagedCodexStack, SESSION_WORKSPACE};
use central_link_protocol::session_create_rpc::{
    CreateRemoteSessionReply, CreateRemoteSessionRequest, RemoteSessionAccess,
};
use central_person_link_client::test_support::{
    fixture_authority::FixturePerson, fixture_signin::ApprovalSignIn,
};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, EndpointRef, MessageContent,
    MessageDelivery, OperationId, ProviderIdentity, RouterAccess, SessionRef,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_events::{SESSION_LOG_FILE_NAME, session_log_key};
use switchboard_session_payloads::session_client::AgentLoadState;
use switchboard_session_store::ProviderOperationStore;

#[tokio::test]
async fn remote_codex_first_prompt_uses_the_live_unmaterialized_thread() {
    for access in [
        RemoteSessionAccess::WriteRestricted,
        RemoteSessionAccess::WorkspaceWrite,
    ] {
        for mode in ["auto", "default", "plan"] {
            for model in [Some("gpt-5.6-sol"), None] {
                for effort in [Some("medium"), None] {
                    eprintln!("person create {access:?} {mode} {model:?} {effort:?}");
                    assert_first_turn(access, mode, model, effort).await;
                }
            }
        }
    }
}

async fn assert_first_turn(
    access: RemoteSessionAccess,
    mode: &str,
    model: Option<&str>,
    effort: Option<&str>,
) {
    let (policy, profile, base) = match access {
        RemoteSessionAccess::WriteRestricted => (
            RouterAccess::WriteRestricted,
            "router-write-restricted",
            ":read-only",
        ),
        RemoteSessionAccess::WorkspaceWrite => (
            RouterAccess::WorkspaceWrite,
            "router-workspace-write",
            ":workspace",
        ),
    };
    let stack = ManagedCodexStack::start().await;
    stack.registration_hold.release.cancel();
    let host = stack.start_host().await;
    let signin = ApprovalSignIn::start(
        stack.clock.clone(),
        stack.central.origin(),
        FixturePerson {
            organization: ORGANIZATION,
            person: OWNER,
            subject: OWNER_SUBJECT,
            policy: POLICY,
            session: SESSION,
        },
        |now, _| {
            let mut person = Person::witnessing_owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        },
    )
    .await;
    let supervisor = host
        .provider_supervisor_for_test()
        .expect("native supervisor");
    let result = signin
        .client()
        .create_remote_session(CreateRemoteSessionRequest {
            operation_id: CREATE_FIRST.to_owned(),
            target_machine_id: stack.enrolled.address.machine_id.clone(),
            workspace_id: Some(SESSION_WORKSPACE.parse().unwrap()),
            agent_program: fleet_identity_protocol::HarnessKind::Codex,
            working_directory: stack.workspace.to_string_lossy().into_owned(),
            access,
            mode: mode.to_owned(),
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
            fast: None,
            work_roots: Vec::new(),
            caller_session: None,
            delegate: false,
        })
        .await
        .unwrap();
    let CreateRemoteSessionReply::Created {
        target,
        central_session_id,
        provider_endpoint,
    } = result
    else {
        panic!("person create did not settle: {result:?}")
    };
    assert_eq!(target.machine_id, stack.enrolled.address.machine_id);
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: provider_endpoint.service_id.try_into().unwrap(),
            endpoint_id: provider_endpoint.endpoint_id.try_into().unwrap(),
        },
        session_id: target.session_id.as_str().to_owned().try_into().unwrap(),
    };
    assert_eq!(target.endpoint.service_id, *host.service_id());
    assert_eq!(String::from(target.session_id.clone()), FIRST_MANAGED_CHAT);
    stack.assert_registered(&target).await;
    assert!(
        supervisor.has_live_owner(&target.endpoint, FIRST_MANAGED_CHAT),
        "legacy creation bypassed the Codex supervisor"
    );
    let mut store = ProviderOperationStore::open(&stack.service.join("provider-operations.sqlite"))
        .await
        .unwrap();
    let record = store.session_record(&target).await.unwrap().unwrap();
    assert_eq!(record.requested_policy.access, policy);
    let initial = supervisor
        .client_capabilities(record.clone(), true, true, true)
        .await
        .unwrap();
    assert_eq!(initial.state, AgentLoadState::Loaded);
    let mut snapshots = supervisor.session_owner_for(&target).unwrap().snapshots();
    snapshots
        .wait_for(|s| {
            matches!(
                &s.projection.skills,
                session_event_model::SkillView::Available { .. }
            )
        })
        .await
        .unwrap();
    let view = supervisor
        .client_capabilities(record.clone(), true, true, true)
        .await
        .unwrap();
    assert_eq!(view.state, AgentLoadState::Loaded);
    assert!(view.models.iter().any(|row| row.id == "gpt-5.6-sol"));
    assert!(view.modes.iter().any(|row| row.id == "plan"));
    assert!(view.skills.iter().any(|row| row.name == "fixture-skill"));
    let frames = stack.native.requests().await;
    let starts = frames
        .iter()
        .filter(|r| r["method"] == "thread/start")
        .collect::<Vec<_>>();
    assert_eq!(starts.len(), 1);
    let params = &starts[0]["params"];
    assert_eq!(params["permissions"], profile);
    assert_eq!(
        params["config"][format!("permissions.{profile}.extends")],
        base
    );
    assert_eq!(params["approvalsReviewer"], "auto_review");
    assert!(params.get("sandbox").is_none());
    for tool in ["router-session", "router-coordination", "router-workspace"] {
        assert_eq!(params["config"]["mcp_servers"][tool]["required"], true);
    }
    assert!(
        !frames
            .iter()
            .any(|r| r["method"] == "thread/resume" || r["method"] == "turn/start")
    );
    let central = host
        .registration_for_test()
        .unwrap()
        .registered_central_session_id(&target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(central.as_str(), central_session_id.as_str());
    let key = session_log_key(&ProviderIdentity::session_to_board(&target).unwrap());
    host.until_session_log_idle_for_test().await;
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(stack.service.join(SESSION_LOG_FILE_NAME))
            .read_only(true),
    )
    .await
    .unwrap();
    let history: String = sqlx::query_scalar(
        "SELECT current_history_id FROM session_headers
         WHERE session_key=? AND agent_kind='codex-local' AND agent_session_id=?
         AND central_session_id=? AND workspace_id=?",
    )
    .bind(key.as_str())
    .bind(FIRST_MANAGED_CHAT)
    .bind(central.as_str())
    .bind(SESSION_WORKSPACE)
    .fetch_one(&mut db)
    .await
    .unwrap();
    let turns: i64 = sqlx::query_scalar("SELECT count(*) FROM session_turns WHERE history_id=?")
        .bind(&history)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(turns, 0);

    let operation_id: OperationId = "019f0000-0000-7000-8000-00000000c123"
        .to_owned()
        .try_into()
        .unwrap();
    supervisor
        .prompt(ConversationPromptRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: record.created_by,
            approver: record.approver,
            delivery: MessageDelivery::Auto,
            input_id: None,
            prompt: MessageContent::HumanUser {
                text: "app first prompt".to_owned().try_into().unwrap(),
            },
        })
        .await
        .unwrap();
    let result = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap();
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::PromptCompleted {
                response: Some(answer),
                ..
            },
    } = result.output
    else {
        panic!("first prompt did not complete: {:?}", result.output);
    };
    assert_eq!(answer.as_str(), "verified remote turn");
    let frames = stack.native.requests().await;
    let turns: Vec<_> = frames
        .iter()
        .filter(|r| r["method"] == "turn/start")
        .collect();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["params"]["threadId"], FIRST_MANAGED_CHAT);
    if mode == "plan" {
        assert_eq!(turns[0]["params"]["collaborationMode"]["mode"], "plan");
    }
    assert!(!frames.iter().any(|r| r["method"] == "thread/resume"));
    host.until_session_log_idle_for_test().await;
    let turns: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM session_turns WHERE history_id=? AND closed_event_id IS NOT NULL",
    )
    .bind(&history)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(turns, 1);
    drop(supervisor);
    host.shutdown().await.unwrap();
    signin.close().await;
    stack.native.close().await;
    stack.central.close().await.unwrap();
}
