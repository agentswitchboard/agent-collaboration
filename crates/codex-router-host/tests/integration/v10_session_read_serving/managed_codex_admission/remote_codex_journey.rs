//! Two real enrolled Host runtimes and a deterministic native app-server on each Mac.
use super::*;
use collaboration_client::RemoteCreatePromptResult;
use collaboration_protocol::{
    MessageDelivery, RequestedSessionKind,
    remote_sessions::{
        ListWorkspaceSessionsReply, RemoteControlResult, RemotePromptInput, RemotePromptResult,
        RemoteSessionAction, SavedSessionState, SessionRef as Address, WorkspaceSessionsInput,
    },
};

fn assert_reply(result: RemotePromptResult, address: &Address) {
    let RemotePromptResult::RemoteCompleted {
        target,
        response,
        stop_reason,
        ..
    } = result
    else {
        panic!("expected completed turn: {result:?}")
    };
    assert_eq!(&target, address);
    assert_eq!(response, "verified remote turn");
    assert_eq!(stop_reason, "completed");
}

async fn another_turn(
    client: &CollaborationClient,
    caller: &SessionRef,
    address: &Address,
    operation: &str,
) -> RemotePromptInput {
    let prompt = RemotePromptInput {
        operation_id: operation.to_owned().try_into().expect("turn operation ID"),
        target: address.clone(),
        delivery: MessageDelivery::Auto,
        effort: Some("medium".to_owned()),
        text: "remote check".to_owned().try_into().expect("prompt text"),
    };
    for _ in 0..2 {
        let reply = client
            .prompt_on_machine(&prompt, caller, CALL_BUDGET)
            .await
            .expect("prompt on the resumed target");
        assert_reply(reply, address);
    }
    prompt
}

#[tokio::test]
async fn remote_codex_create_prompt_list_reopen_and_restart_share_one_address() {
    let stack = ManagedCodexStack::start().await;
    stack.registration_hold.release.cancel();
    let codex_home = stack.enrolled.root().join("codex");
    std::fs::create_dir_all(&codex_home).expect("target Codex home");
    std::fs::write(
        codex_home.join("config.toml"),
        super::personal_plain_set::PLAIN,
    )
    .expect("target settings");
    let target = stack.start_host().await;
    let SourceHost {
        source,
        client,
        caller,
        native,
        _root,
        _service_root,
        _wire,
    } = source_host(&stack).await;
    let machine = stack.enrolled.address.machine_id.clone();
    let mut create = create_input(&caller, &stack.workspace, CREATE_FIRST);
    create.session_kind = Some(RequestedSessionKind::Ordinary);
    let first = ConversationClient::create_and_prompt_on_machine(
        &client,
        &machine,
        &ConversationCreatePromptInput {
            create,
            prompt_operation_id: Some(
                CREATE_SECOND
                    .to_owned()
                    .try_into()
                    .expect("first prompt ID"),
            ),
            message: PublicPromptContent::HumanUser {
                text: "remote check"
                    .to_owned()
                    .try_into()
                    .expect("first prompt text"),
            },
            prompt_effort: Some("high".into()),
        },
        CALL_BUDGET,
    )
    .await
    .expect("remote composite");
    let page = client
        .workspace_sessions_list(&WorkspaceSessionsInput {
            caller_session_id: Some(caller.session_id.clone()),
            machine_id: Some(machine.clone()),
            ..Default::default()
        })
        .await
        .expect("list remote sessions");
    let ListWorkspaceSessionsReply::Listed {
        sessions,
        skipped_rows: 0,
        ..
    } = page
    else {
        panic!("invalid list: {page:?}")
    };
    let [row] = sessions.as_slice() else {
        panic!("expected only the new session on the target: {sessions:?}")
    };
    assert_eq!(row.machine_id, machine);
    assert_eq!(row.session_id.as_str(), FIRST_MANAGED_CHAT);
    let address = Address {
        machine_id: row.machine_id.clone(),
        session_id: row.session_id.clone(),
    };
    let RemoteCreatePromptResult::Prompt(reply) = first else {
        panic!("missing composite prompt")
    };
    assert_reply(reply, &address);
    for (action, id) in [
        (RemoteSessionAction::Close, CREATE_DEPTH_TWO),
        (RemoteSessionAction::Reopen, CREATE_DEPTH_THREE_REFUSED),
    ] {
        let result = client
            .control_on_machine(
                action,
                &address,
                &id.to_owned().try_into().expect("control ID"),
                &caller,
            )
            .await
            .expect("saved control reply");
        let RemoteControlResult::RemoteSaved {
            state,
            target_notified,
            ..
        } = result;
        assert!(target_notified);
        assert_eq!(
            matches!(state, SavedSessionState::Open {}),
            action == RemoteSessionAction::Reopen
        );
        assert!(
            ManagedSessionTokenFiles::new(&stack.service)
                .read(FIRST_MANAGED_CHAT)
                .expect("managed token")
                .is_some()
        );
    }
    let before_restart = another_turn(
        &client,
        &caller,
        &address,
        "019f0000-0000-7000-8000-000000006c07",
    )
    .await;
    target.shutdown().await.expect("first Host shutdown");
    let restarted = stack.start_host().await;
    let repeated = client
        .prompt_on_machine(&before_restart, &caller, CALL_BUDGET)
        .await;
    assert!(
        matches!(&repeated,Err(collaboration_client::ClientError::Rejected{data:Some(data),..}) if data.get("reason").and_then(serde_json::Value::as_str)==Some("hostRestarted")),
        "durable repeat: {repeated:?}"
    );
    another_turn(
        &client,
        &caller,
        &address,
        "019f0000-0000-7000-8000-000000006c08",
    )
    .await;
    let large = format!("{}🦁{}", "a".repeat(128 * 1024 - 1), "b".repeat(172 * 1024));
    let answer = client
        .prompt_on_machine(
            &RemotePromptInput {
                target: address.clone(),
                operation_id: collaboration_protocol::OperationId::generate(),
                delivery: MessageDelivery::Auto,
                effort: None,
                text: large.clone().try_into().expect("valid large message"),
            },
            &caller,
            CALL_BUDGET,
        )
        .await
        .expect("multipart answer");
    let RemotePromptResult::RemoteCompleted { response, .. } = answer else {
        panic!("multipart answer missing")
    };
    assert_eq!(response.len(), large.len() * 3);
    assert!(response == large.repeat(3));
    let turns = stack.native.turns();
    assert_eq!(turns.len(), 4);
    for (thread, config) in turns {
        assert_eq!(thread, FIRST_MANAGED_CHAT);
        super::reloaded_thread::assert_has_our_set_once(&config);
        let session = &config["mcp_servers"]["router-session"];
        assert_eq!(session["disabled_tools"], json!(["conversation_close"]));
        assert_eq!(session["default_tools_approval_mode"], "approve");
    }
    let frames = stack.native.requests().await;
    let servers = frames
        .iter()
        .find(|frame| frame["method"] == "thread/start")
        .and_then(|frame| frame.pointer("/params/config/mcp_servers"))
        .expect("remote thread received the target Mac's server settings");
    assert_eq!(servers["agent-router-session"]["enabled"], false);
    assert_eq!(
        servers["router-session"]["disabled_tools"],
        serde_json::json!(["conversation_close"])
    );
    assert_eq!(
        servers["router-session"]["default_tools_approval_mode"],
        "approve"
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["method"] == "turn/start")
            .count(),
        4
    );
    assert_eq!(
        frames
            .iter()
            .filter(|frame| frame["method"] == "thread/resume")
            .count(),
        3
    );
    assert!(
        native
            .requests()
            .await
            .iter()
            .all(|frame| frame["method"] != "turn/start")
    );
    restarted.shutdown().await.expect("second Host shutdown");
    source.shutdown().await.expect("caller shutdown");
    native.close().await;
    stack.native.close().await;
    stack.central.close().await.expect("Central shutdown");
}

pub(super) struct SourceHost {
    pub(super) source: CollaborationRuntime,
    pub(super) client: CollaborationClient,
    pub(super) caller: SessionRef,
    pub(super) native: NativeFixture,
    _root: tempfile::TempDir,
    _service_root: tempfile::TempDir,
    _wire: WireTap,
}

pub(super) async fn source_host(stack: &ManagedCodexStack) -> SourceHost {
    let root = socket_root().expect("native socket root");
    let service_root = enrolled_host::socket_directory();
    let central = &stack.central;
    let source_mac = EnrolledFixtureMac::enroll(
        root.path(),
        "source",
        stack.clock.clone(),
        stack
            .central
            .organization_id
            .as_str()
            .parse()
            .expect("organization ID"),
        |machine| async move {
            let (enrollment, secret) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000da16")
                .await
                .expect("source enrollment");
            (
                enrollment.parse().expect("enrollment ID"),
                switchboard_machine_enrollment::SecretValue::new(secret).expect("fixture bearer"),
            )
        },
    )
    .await;
    stack
        .central
        .allow_session_workspace(source_mac.address.machine_id.as_str())
        .await
        .expect("workspace grant");
    let service = private_directory(&service_root.path().join("c"));
    let native = NativeFixture::start(root.path(), &stack.workspace, &service).await;
    let source_wire = WireTap::start_with_hold(&stack.central.origin(), None).await;
    let source = stack
        .start_enrolled(
            &Arc::new(source_mac),
            &native,
            &service,
            root.path(),
            &source_wire,
            enrolled_host::HostPrograms {
                accounts: false,
                bridge: Some(enrolled_host::fixture_bridge()),
                providers: vec![],
            },
        )
        .await;
    let (caller, _) = admit_lead(stack, &source).await;
    let client =
        CollaborationClient::connect_fixture(&service, "remote-source", stack.clock.clone())
            .await
            .expect("source client");

    SourceHost {
        source,
        client,
        caller,
        native,
        _root: root,
        _service_root: service_root,
        _wire: source_wire,
    }
}
