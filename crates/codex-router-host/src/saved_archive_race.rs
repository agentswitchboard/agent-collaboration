//! Drive a saved-session race against the load fixture.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum ArchiveSource {
    Command,
    Central,
}

async fn end_at_central(
    supervisor: &ExternalProviderSupervisor,
    messages: &switchboard_message_system::MessageSystem,
    target: &SessionRef,
    clock: &ManualClock,
) {
    use central_link_protocol::session_lifecycle_rpc::EndFleetSessionRpc;
    use fleet_identity_protocol::{
        EndFleetSession, EndFleetSessionReply, EndSessionTarget, RouterEndCause,
    };
    use switchboard_message_system::CentralWorkOutcome;
    let calls = messages.central_calls();
    let link = calls.registered_link().unwrap();
    let session_id = supervisor
        .registration_slot()
        .get()
        .unwrap()
        .registered_central_session_id(target)
        .await
        .unwrap()
        .unwrap();
    let reply = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            link.enrollment().organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id,
                    attachment_generation: workspace_ids::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(10)),
        )
        .await;
    assert!(matches!(
        reply,
        CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { .. })
    ));
    supervisor
        .start_central_registration_reconciliation(messages.status())
        .await;
}

pub(super) async fn archive_during_load(source: ArchiveSource) {
    use collaboration_protocol::ProviderIdentity;
    use session_event_model::{SessionEvent, SessionState};
    use switchboard_message_system::test_support::EPOCH;
    use switchboard_session_command_service::{
        ArchiveOutcome, CentralSessionCommandPort, turn_end_channel,
    };

    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let (central, _enrolled, mac) = crate::provider_test_support::enroll_session_mac(&clock).await;
    let root = collaboration_central_tokio::test_support::socket_root().unwrap();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("provider.sqlite"))
            .await
            .unwrap(),
    ));
    let identity = ExternalProviderSupervisor::schedule_fixture_binding();
    let target = SessionRef {
        endpoint: identity.endpoint.clone(),
        session_id: SESSION.to_owned().try_into().unwrap(),
    };
    let socket = root.path().join("load.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let script = AcpFixtureScript::new()
        .expect_request("init","initialize",json!({"protocolVersion":1}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}))
        .expect_request("load","session/load",json!({"sessionId":SESSION}))
        .wait_for_socket_signal(&socket)
        .respond("load",json!({}))
        .wait_for_socket_signal(&socket);
    let (supervisor, hub) = bind_scripted_provider(
        identity,
        script.launch(),
        store.clone(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .unwrap();
    let supervisor = Arc::new(supervisor);
    let credentials = CredentialsStore::open_in_directory_with_clock(root.path(), clock.as_ref())
        .await
        .unwrap();
    install_registration(
        &supervisor,
        store.clone(),
        &mac.system,
        Arc::new(Mutex::new(credentials)),
        root.path(),
    )
    .await;
    let operator =
        crate::provider_test_support::register_sleeping_session(&supervisor, &target, root.path())
            .await;
    let session = ProviderIdentity::session_to_board(&target).unwrap();
    let ownership = Arc::new(OwnershipGate::default());
    ownership.release.notify_one();
    let load = ensure_provider_session_loaded(
        &supervisor,
        &store,
        ownership.as_ref(),
        &target,
        LoadPolicy::MayLoad,
    );
    tokio::pin!(load);
    let (release, _) = tokio::select! {
        reached = listener.accept() => reached.unwrap(),
        result = &mut load => panic!("load stopped before wire: {result:?}"),
    };
    let owner = supervisor.session_owner_for(&target).unwrap();
    let snapshots = owner.snapshots();
    let SessionLifecycle::Loading { generation, .. } = snapshots.borrow().lifecycle else {
        panic!("missing loading run")
    };
    let mut reader = hub.attach_or_prepare_live(session.clone()).await.unwrap();
    match source {
        ArchiveSource::Command => {
            let shared = Arc::new(SharedSessionStore::new(store.clone()));
            let adapter = crate::session_command_adapter::HostSessionCommandAdapter {
                owner_person: None,
                supervisor: supervisor.clone(),
                hub: Arc::new(collaboration_service::JoinedSessionEventHub::new(
                    hub.clone(),
                    shared.clone(),
                )),
                restore_store: store.clone(),
                store: shared,
                ownership: ownership.clone(),
                local_owner: operator,
                turn_ends: turn_end_channel().0,
            };
            let key = switchboard_session_log::SessionLogKey::for_hub_session(
                &String::from(target.endpoint.service_id.clone()),
                &String::from(target.endpoint.endpoint_id.clone()),
                SESSION,
            );
            assert!(matches!(
                adapter
                    .end_session(&key, workspace_ids::AttachmentGeneration::INITIAL)
                    .await
                    .unwrap(),
                ArchiveOutcome::Archived
            ));
        }
        ArchiveSource::Central => end_at_central(&supervisor, &mac.system, &target, &clock).await,
    }
    // Both an owner rebase and an archive replace the hub's broadcast channel.
    loop {
        match reader.receiver.recv().await.unwrap().event {
            SessionEvent::ResyncRequired { .. } => {
                reader = hub.attach_loaded_live(&session).await.unwrap();
                if hub.live_state(&session).await == Some(SessionState::Archived) {
                    break;
                }
            }
            SessionEvent::StateChanged {
                state: SessionState::Archived,
            } => break,
            SessionEvent::StateChanged { state } => assert_eq!(state, SessionState::Unloaded),
            _ => {}
        }
    }
    let mut archived = hub.attach_loaded_live(&session).await.unwrap();
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Archived));
    owner.drain_events_for_test().await;
    let retired = SessionLifecycle::NotLoaded { last: generation };
    assert_eq!(snapshots.borrow().lifecycle, retired);
    assert!(matches!(
        load.await,
        ProviderSessionLoadOutcome::ClosedWhileLoading {
            phase: RestorePhase::Attempted
        }
    ));
    assert!(matches!(
        store
            .lock()
            .await
            .session_state_for_target(&target)
            .await
            .unwrap(),
        Some((SessionDesiredState::Archived, _))
    ));
    drop(release);
    // The second connection is only made after the agent wrote the late reply.
    let (answered, _) = listener.accept().await.unwrap();
    owner.drain_events_for_test().await;
    assert_eq!(snapshots.borrow().lifecycle, retired);
    assert_eq!(hub.live_state(&session).await, Some(SessionState::Archived));
    assert!(matches!(
        archived.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    drop(answered);
    supervisor.shutdown().await.unwrap();
    assert_eq!(
        mac.system.close().await,
        switchboard_message_system::CloseReport::Closed
    );
    central.close().await.unwrap();
}
