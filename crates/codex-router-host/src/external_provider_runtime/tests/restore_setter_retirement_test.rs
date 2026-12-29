use super::*;
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restore_close_and_connection_loss_while_mode_and_fast_off_wait_preserve_attempt_stamps() {
    check_restore_setter_retirement("mode", true).await;
    check_restore_setter_retirement("mode", false).await;
    check_restore_setter_retirement("fast", true).await;
    check_restore_setter_retirement("fast", false).await;
}

#[cfg(unix)]
async fn check_restore_setter_retirement(setting: &str, close: bool) {
    use crate::provider_test_support::{
        AcpFixtureScript, bind_scripted_provider, fixture_runtime_for,
    };
    use acp_client_runtime::owner_wire::OpeningPausePoint;
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
        ConversationOperationSettlement, ConversationOperationWaitOutput,
        ConversationOperationWaitRequest, ProviderOperationEffect, ProviderRequestedPolicy,
        ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
    };
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{
            OwnerEvent, RemoteEffect, RestoreDisposition, RestoreFailure, RestorePhase,
        },
    };
    use serde_json::json;
    use switchboard_session_store::ProviderOperationStore;

    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("fixture root");
    let receipt = root.path().join("setter.jsonl");
    let setter_socket = root.path().join("setter.sock");
    let setter_gate = tokio::net::UnixListener::bind(&setter_socket).expect("bind setter gate");
    let socket = root.path().join("s.sock");
    let gate = tokio::net::UnixListener::bind(&socket).expect("bind the peer-loss gate");
    let (category, initial, requested) = if setting == "mode" {
        ("mode", "ask", "plan")
    } else {
        ("model_config", "on", "off")
    };
    let catalogue = |current| {
        json!({"configOptions": [{
            "id": setting, "name": setting, "category": category, "type": "select",
            "currentValue": current,
            "options": [{"value": initial, "name": initial}, {"value": requested, "name": requested}],
        }]})
    };
    let session = "held-restore-session";
    let mut created = catalogue(initial);
    created["sessionId"] = json!(session);
    let params = json!({"sessionId": session, "configId": setting, "value": requested});
    let fixture = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond("init", json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}}))
        .expect_request("create", "session/new", json!({}))
        .respond("create", created)
        .expect_request("configure", "session/set_config_option", params.clone())
        .respond("configure", catalogue(requested))
        .expect_request("load", "session/load", json!({"sessionId": session}))
        .respond("load", catalogue(initial))
        .expect_recorded_request("setting", "session/set_config_option", params, &receipt)
        .wait_for_socket_signal(&setter_socket);
    let fixture = if close {
        fixture
            .expect_request("close", "session/close", json!({"sessionId": session}))
            .respond("close", json!({}))
            .respond("setting", catalogue(requested))
    } else {
        fixture.wait_for_socket_signal(&socket).exit()
    };
    let binding = switchboard_session_store::store_fixture::mock_binding();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("fixture store"),
    ));
    let (host, _) = bind_scripted_provider(
        binding.clone(),
        fixture.launch(),
        store,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("compose an ACP Host");
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: SessionId::try_from(session.to_owned()).expect("peer session"),
    };
    let runtime = fixture_runtime_for(&host, &target.endpoint).expect("provider runtime");
    let directory =
        ProviderWorkingDirectory::try_from(root.path().display().to_string()).expect("cwd");
    let policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 60.try_into().expect("wait budget"),
    };
    let create = OperationId::generate();
    host.create(ConversationCreateRequest {
        session_kind: None,
        operation_id: create.clone(),
        endpoint: target.endpoint.clone(),
        generation: Some(binding.generation.clone()),
        working_directory: directory.clone(),
        created_by: target.clone().into(),
        approver: target.clone().into(),
        requested_policy: policy.clone(),
        settings: Some(ProviderRequestedSettings {
            mode: Some(if setting == "mode" { requested } else { "auto" }.to_owned()),
            fast: (setting == "fast").then(|| requested.to_owned()),
            ..Default::default()
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    })
    .await
    .expect("create configured session");
    assert!(
        matches!(host.wait(wait(create)).await.expect("initial create succeeds").output,
        ConversationOperationWaitOutput::Available { settlement: ConversationOperationSettlement::Created { target: created, .. } } if created == target)
    );
    let owner = host.session_owner_for(&target).expect("registered owner");
    let mut snapshots = owner.snapshots();
    let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle else {
        panic!("created run is not live");
    };
    owner
        .report_event(OwnerEvent::RunLost(generation))
        .expect("retire the first run while retaining its Fast Off preference");
    snapshots
        .wait_for(|snapshot| snapshot.lifecycle == SessionLifecycle::NotLoaded { last: generation })
        .await
        .expect("first run retired");
    let wire = runtime.client.owner_wire();
    let take = wire.pause_opening_for_test(OpeningPausePoint::BeforeSetterTake);
    let restore = OperationId::generate();
    host.load(ConversationLoadRequest {
        operation_id: restore.clone(),
        target: target.clone(),
        generation: Some(binding.generation.clone()),
        working_directory: directory,
        requested_by: target.clone().into(),
        approver: target.clone().into(),
        requested_policy: policy,
    })
    .await
    .expect("restore is admitted");
    take.reached
        .await
        .expect("restore reached the exact setter writer boundary");
    let reply = wire.hold_taken_reply_for_test();
    take.release
        .send(())
        .expect("let the ordered writer take the setter");
    reply
        .reached
        .await
        .expect("hold the taken setter reply across retirement");
    let pending = host.wait(wait(restore.clone()));
    tokio::pin!(pending);
    tokio::select! {
        connected = setter_gate.accept() => {
            let (mut release, _) = connected.expect("peer recorded the setter");
            tokio::io::AsyncWriteExt::write_all(&mut release, b"1")
                .await
                .expect("release setter gate");
            let mut closed = [0u8; 1];
            assert_eq!(
                tokio::io::AsyncReadExt::read(&mut release, &mut closed)
                    .await
                    .expect("peer exited setter gate"),
                0
            );
        }
        result = &mut pending => panic!("restore settled before its {setting} write: {result:?}"),
    }
    let loading = owner.snapshots().borrow().lifecycle;
    let SessionLifecycle::Loading {
        generation,
        attempt,
        ..
    } = loading
    else {
        panic!("{setting} reply was held but restore is {loading:?}");
    };
    assert_eq!(
        attempt,
        LoadAttempt(Uuid::parse_str(restore.as_str()).expect("operation UUID"))
    );

    if close {
        let operation_id = OperationId::generate();
        host.close(ConversationCloseRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: Some(binding.generation),
            requested_by: target.clone().into(),
            approver: target.clone().into(),
        })
        .await
        .expect("close is admitted while the setter waits");
        assert!(matches!(
            host.wait(wait(operation_id))
                .await
                .expect("peer confirms close")
                .output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Closed {
                    router_closed: false,
                    ..
                }
            }
        ));
    } else {
        let (disconnect, _) = gate
            .accept()
            .await
            .expect("peer read setting and waits to exit");
        drop(disconnect);
    }
    let failure = pending.await.expect_err("the pending restore is retired");
    assert_eq!(failure.operation_id, Some(restore));
    assert_eq!(failure.effect, ProviderOperationEffect::Applied);
    let settled = owner
        .snapshots()
        .borrow()
        .last_restore
        .clone()
        .expect("restore settlement");
    assert_eq!(
        settled.attempt,
        RunAttempt {
            generation,
            attempt
        }
    );
    assert_eq!(settled.phase, RestorePhase::Attempted);
    assert_eq!(
        settled.disposition,
        RestoreDisposition::Retired {
            failure: if close {
                RestoreFailure::Closed
            } else {
                RestoreFailure::Disconnected
            },
            remote: RemoteEffect::Applied,
        }
    );
    assert_eq!(
        owner.snapshots().borrow().lifecycle,
        SessionLifecycle::NotLoaded { last: generation }
    );
    reply
        .release
        .send(())
        .expect("allow the retired setter reply to settle");
    host.shutdown().await.expect("stop fixture Host");
}
