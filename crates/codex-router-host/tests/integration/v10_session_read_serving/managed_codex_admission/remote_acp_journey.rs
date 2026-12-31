//! Exercise each provider through the real two-Host registration and command paths.
use super::remote_codex_journey::{SourceHost, source_host};
use super::*;
use codex_router_host::{
    ExternalProviderLaunchBinding as Binding, ExternalProviderStartup as Startup,
};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use collaboration_protocol::{
    MessageDelivery, OperationId, RequestedSessionKind,
    remote_sessions::{
        ListWorkspaceSessionsReply, RemoteControlResult, RemotePromptInput, RemotePromptResult,
        RemoteSessionAction, SessionRef as Address, WorkspaceSessionsInput,
    },
};
use router_clock::ClockNow;
use std::os::unix::fs::PermissionsExt as _;

async fn providers(stack: &ManagedCodexStack) -> (Vec<Startup>, tempfile::TempDir) {
    let root = stack.root.path();
    let claude = crate::provider_fixture_launch::host_sdk(&root.join("capture.jsonl"), "daily");
    let cursor = crate::provider_send_behaviour::cursor_reactive(&root.join("cursor.jsonl"), &[]);
    std::fs::create_dir_all(env!("CARGO_TARGET_TMPDIR")).expect("profile parent");
    let agy_home_dir = tempfile::Builder::new()
        .prefix("agy-prof-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("private AGY profile directory");
    let home = agy_home_dir.path().to_path_buf();
    for (key, value) in [("principal", "fixture"), ("quota", "0.9"), ("prefix", "1")] {
        std::fs::write(home.join(key), value).expect("profile metadata");
    }
    let accounts = AsyncSqliteStateStore::open(&provider_proxy_database_path(root))
        .await
        .expect("profile database");
    let now = stack.clock.utc_now();
    accounts
        .register_antigravity_account(
            AntigravityAccountId::new(now).expect("fixture account ID"),
            &AntigravityAccountLabel::parse("fixture").expect("fixture account label"),
            &AntigravityProfileHome::parse(&home).expect("private profile"),
            &EnrolledPrincipal::from_status("fixture").expect("fixture principal"),
            now,
        )
        .await
        .expect("register account");
    accounts.close().await.expect("close profiles");
    node_test_fixture::write_node_fixture(
        &root.join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &serde_json::Value::Null,
    )
    .expect("AGY peer");
    let mut agy = Binding::antigravity(root.join("agy"), vec!["acp".into()]).expect("AGY launch");
    agy.antigravity_root = Some(root.to_owned());
    let launches = [claude, cursor, agy]
        .into_iter()
        .map(|binding| {
            Startup::Launch(Box::new(
                binding.with_mcp_stdio_bridge(enrolled_host::fixture_bridge()),
            ))
        })
        .collect();
    (launches, agy_home_dir)
}

async fn start_target(stack: &ManagedCodexStack, launches: Vec<Startup>) -> CollaborationRuntime {
    stack
        .start_enrolled(
            &stack.enrolled,
            &stack.native,
            &stack.service,
            stack.root.path(),
            &stack.wire,
            enrolled_host::HostPrograms {
                bridge: Some(enrolled_host::fixture_bridge()),
                providers: launches,
            },
        )
        .await
}

async fn prompt(source: &SourceHost, address: &Address, label: &str) {
    let request = RemotePromptInput {
        operation_id: OperationId::generate(),
        target: address.clone(),
        text: label.to_owned().try_into().expect("valid prompt text"),
        delivery: MessageDelivery::Auto,
        effort: None,
    };
    for _ in 0..2 {
        let result = source
            .client
            .prompt_on_machine(&request, &source.caller, CALL_BUDGET)
            .await;
        assert!(
            matches!(&result,Ok(RemotePromptResult::RemoteCompleted{target,operation_id,..}) if target==address && *operation_id==request.operation_id),
            "{label}: {result:?}"
        );
    }
}

#[tokio::test]
async fn remote_acp_starts_loads_reopened_sessions_and_restores_after_restart() {
    let stack = ManagedCodexStack::start().await;
    stack.registration_hold.release.cancel();
    let (launches, agy_home_dir) = providers(&stack).await;
    let target = start_target(&stack, launches.clone()).await;
    let source = source_host(&stack).await;
    let machine = stack.enrolled.address.machine_id.clone();
    let mut addresses = vec![];
    let mut failures = vec![];
    for endpoint in ["claude-local", "cursor-local", "antigravity-local"] {
        let mut create = create_input(
            &source.caller,
            &stack.workspace,
            OperationId::generate().as_str(),
        );
        create.endpoint.endpoint_id = endpoint.to_owned().try_into().expect("endpoint ID");
        create.session_kind = Some(RequestedSessionKind::Ordinary);
        create.mode = Some(
            if endpoint == "claude-local" {
                "acceptEdits"
            } else {
                "auto"
            }
            .to_owned(),
        );
        create.model = None;
        create.effort = None;
        let operation_id = create.operation_id.clone();
        let access = CollaborationAccess::api(source.client.directory());
        let outcome =
            ConversationClient::create_on_machine(&access, create, machine.as_str(), CALL_BUDGET)
                .await;
        let Ok(ConversationCreateOutcome::Created {
            target: created, ..
        }) = outcome
        else {
            use collaboration_contracts::ProviderConversationBackend as _;
            let owner = target
                .provider_supervisor_for_test()
                .expect("provider supervisor");
            let inspected = owner
                .wait(collaboration_protocol::ConversationOperationWaitRequest {
                    operation_id,
                    timeout_seconds: 1u32.try_into().expect("valid wait"),
                })
                .await;
            let detail = match inspected {
                Ok(result) => format!("{:?} {:?}", result.operation.stage, result.operation.effect),
                Err(error) => format!(
                    "{:?}/{:?}: {}",
                    error.kind,
                    error.stage,
                    String::from(error.message)
                ),
            };
            failures.push(format!(
                "remote {endpoint} create: {outcome:?} target: {detail}"
            ));
            continue;
        };
        assert_eq!(&created.endpoint.service_id, target.service_id());
        let page = source
            .client
            .workspace_sessions_list(&WorkspaceSessionsInput {
                machine_id: Some(machine.clone()),
                caller_session_id: Some(source.caller.session_id.clone()),
                ..Default::default()
            })
            .await
            .expect("workspace page");
        let ListWorkspaceSessionsReply::Listed {
            sessions,
            skipped_rows: 0,
            ..
        } = page
        else {
            panic!("invalid page: {page:?}")
        };
        let row = sessions
            .into_iter()
            .find(|row| row.session_id.as_str() == String::from(created.session_id.clone()))
            .expect("listed remote target");
        let address = Address {
            machine_id: row.machine_id,
            session_id: row.session_id,
        };
        prompt(&source, &address, &format!("loaded {endpoint}")).await;
        for action in [RemoteSessionAction::Close, RemoteSessionAction::Reopen] {
            let saved = source
                .client
                .control_on_machine(action, &address, &OperationId::generate(), &source.caller)
                .await
                .expect("saved session state");
            assert!(matches!(
                saved,
                RemoteControlResult::RemoteSaved {
                    target_notified: true,
                    ..
                }
            ));
        }
        prompt(&source, &address, &format!("reopened {endpoint}")).await;
        addresses.push((endpoint, address));
    }
    assert!(failures.is_empty(), "{failures:?}");
    target.shutdown().await.expect("shutdown before restart");
    let restarted = start_target(&stack, launches).await;
    for (endpoint, address) in addresses {
        prompt(&source, &address, &format!("restarted {endpoint}")).await;
    }
    let receipts = std::fs::read_to_string(agy_home_dir.path().join("prompts.jsonl"))
        .expect("AGY prompt receipt");
    let texts: Vec<_> = receipts
        .lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).expect("prompt record")["text"].clone()
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            "loaded antigravity-local",
            "reopened antigravity-local",
            "restarted antigravity-local"
        ]
    );
    restarted.shutdown().await.expect("shutdown after restart");
    source.source.shutdown().await.expect("shutdown source");
    source.native.close().await;
    stack.native.close().await;
    stack.central.close().await.expect("shutdown Central");
}
