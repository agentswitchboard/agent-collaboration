//! Real joined coverage downstream of the private post-admission seam.

use std::sync::Arc;

use central_link_protocol::session_lifecycle_rpc::{EndFleetSessionRpc, RegisterFleetSessionRpc};

use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationFailureKind, ConversationOperationSettlement,
    ConversationOperationWaitOutput, ConversationOperationWaitRequest, ConversationPromptRequest,
    MessageContent, MessageDelivery, OperationId, ProviderIdentity, ProviderRequestedPolicy,
    ProviderRequestedSettings, RouterAccess, SessionRef,
};
use fleet_identity_protocol::{
    EndFleetSession, EndFleetSessionReply, EndSessionTarget, HarnessKind, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RouterEndCause, SessionCreator, SessionKind,
};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_message_system::CentralWorkOutcome;
use switchboard_message_system::{
    CloseReport,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionEnding,
    ProviderSessionRecord,
};

use super::tests::{
    HostConversationFixture, RegisterReplyHold, fixture_session_key_custody,
    start_register_wire_tap,
};
use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

use super::permission_fixture::{
    assert_fixture_healthy, assert_no_retained_permission, assert_provisional_permission_refused,
    provisional_permission_provider, reject_fixture_mismatch,
};

#[tokio::test]
async fn admitted_start_is_provisional_until_central_answer_and_close_keeps_registration() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-start",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf41")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let (hold, answer_at_tap, release_answer) = RegisterReplyHold::new();
    let (address, wire) = start_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        Some(hold),
    )
    .await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let host_root = tempfile::tempdir().unwrap();
    let release_permission =
        tokio::net::UnixListener::bind(host_root.path().join("ask.sock")).unwrap();
    let host = HostConversationFixture::start_with_launch(
        host_root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
        provisional_permission_provider(host_root.path()),
    )
    .await;
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: "fixture-session-1".to_owned().try_into().unwrap(),
    };
    let caller: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"admitted-test-operator"})).unwrap();
    let operation_id = OperationId::generate();
    let requested_policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    let working_directory = host_root.path().display().to_string().try_into().unwrap();
    let request = ConversationCreateRequest {
        operation_id: operation_id.clone(),
        endpoint: host.binding.endpoint.clone(),
        generation: None,
        working_directory,
        created_by: caller.clone(),
        approver: caller.clone(),
        requested_policy,
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let selected = SESSION_WORKSPACE.parse().unwrap();
    let admitted = host
        .supervisor
        .inner
        .central_start_admission
        .get()
        .unwrap()
        .admit_fixture_start(
            request.clone(),
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(selected),
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.message()));
    host.supervisor.create_admitted(admitted).await.unwrap();
    tokio::select! {
        answer = answer_at_tap => answer.unwrap(),
        () = reject_fixture_mismatch(host_root.path()) => unreachable!("fixture mismatch panics"),
    }

    assert!(matches!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));
    assert!(
        host.store
            .lock()
            .await
            .list_sessions(&target.endpoint)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    let guessed_load = host
        .supervisor
        .load(ConversationLoadRequest {
            operation_id: OperationId::generate(),
            target: target.clone(),
            generation: None,
            working_directory: request.working_directory,
            requested_by: caller.clone(),
            approver: caller.clone(),
            requested_policy: request.requested_policy,
        })
        .await
        .unwrap_err();
    assert_eq!(
        guessed_load.kind,
        ConversationOperationFailureKind::NotFound
    );
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&host.supervisor, &target.endpoint)
            .expect("live ACP client");
    assert_provisional_permission_refused(host_root.path(), &release_permission, &runtime).await;
    assert!(matches!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));

    host.store
        .lock()
        .await
        .lose_next_registration_receipt_for_test();
    release_answer.send(()).unwrap();
    let result = host
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap_or_else(|error| {
            assert_fixture_healthy(host_root.path());
            panic!("registered create failed: {error:?}");
        });
    assert!(
        matches!(&result.output, ConversationOperationWaitOutput::Available { settlement: ConversationOperationSettlement::Created { target: created, .. } } if created == &target),
        "{result:?}"
    );
    let Some(ProviderRegistrationState::Registered {
        binding,
        attachment,
    }) = host
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await
        .unwrap()
    else {
        panic!("the successful start has no durable binding");
    };
    assert!(host.supervisor.owner_session_snapshot(&target).is_some());
    let prompt_id = OperationId::generate();
    host.supervisor
        .prompt(ConversationPromptRequest {
            delivery: MessageDelivery::Auto,
            operation_id: prompt_id.clone(),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller.clone(),
            prompt: MessageContent::HumanUser {
                text: "Registered prompt".to_owned().try_into().unwrap(),
            },
        })
        .await
        .unwrap();
    let prompt = host
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: prompt_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(&prompt.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::PromptCompleted {
            response: Some(response), ..
        },
    } if response.as_str() == "Registered reply"),
        "{prompt:?}"
    );
    assert_eq!(runtime.permission_observation().request_count, 0);
    assert_eq!(runtime.active_approval_count(), 0);
    let sealer = codex_router_secret_store::session_secret_sealer::SessionSecretSealer::load(
        &fixture_session_key_custody(enrolled.root()),
    )
    .await
    .unwrap();
    let context = codex_router_secret_store::session_secret_sealer::SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        &String::from(target.session_id.clone()),
        binding.central_session_id.as_str(),
    )
    .unwrap();
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .unwrap();
    let stored_cred = credentials
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("registered session credential must exist in credentials.sqlite");
    let secret = sealer.open(&context, stored_cred.sealed_secret()).unwrap();
    credentials.close().await.unwrap();
    let plaintext = secret.expose_secret().as_bytes();
    for bytes in [
        std::fs::read(host_root.path().join("provider.sqlite")).unwrap(),
        std::fs::read(host_root.path().join("provider.sqlite-wal")).unwrap(),
        serde_json::to_vec(&result).unwrap(),
    ] {
        assert!(
            !bytes
                .windows(plaintext.len())
                .any(|window| window == plaintext)
        );
        assert_no_retained_permission(&bytes);
    }

    let close_id = OperationId::generate();
    host.supervisor
        .close(ConversationCloseRequest {
            operation_id: close_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .unwrap();
    let close = host
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: close_id,
            timeout_seconds: 30.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(
            &close.output,
            ConversationOperationWaitOutput::Available { settlement: ConversationOperationSettlement::Closed { target: closed, .. } } if closed == &target
        ),
        "{close:?}"
    );
    let central_host = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let row = central_host
        .runtime()
        .statement_host()
        .read(central_storage::Statement {
            sql: "SELECT session_state FROM actor_machine_sessions WHERE central_session_id=?",
            args: vec![central_storage::SqlValue::Text(
                binding.central_session_id.to_string(),
            )],
        })
        .await
        .unwrap();
    assert_eq!(
        row.rows,
        vec![vec![central_storage::SqlValue::Text("active".to_owned())]]
    );

    host.supervisor.shutdown().await.unwrap();
    let mut reopened = switchboard_session_store::ProviderOperationStore::open(
        &host_root.path().join("provider.sqlite"),
    )
    .await
    .unwrap();
    assert!(
        matches!(reopened.provider_registration_state(&target).await.unwrap(), Some(ProviderRegistrationState::Registered { binding: saved, .. }) if saved == binding)
    );
    reopened.close().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let counts = wire.await.unwrap();
    assert_eq!(counts.register_session, 1);
    assert_eq!(counts.end_session, 0);
    central.close().await.unwrap();
}

#[tokio::test]
async fn host_restarts_a_durable_launch_and_catches_up_a_central_end() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-recover",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf42")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let address = switchboard_central_link::DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let calls = mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let workspace: workspace_ids::WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
    let fixture_root = tempfile::tempdir().unwrap();
    let database = fixture_root.path().join("provider.sqlite");
    let endpoint = super::super::tests::binding().endpoint;
    let target = SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            ..endpoint
        },
        session_id: "durably-launched-before-restart"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    let caller: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId":"prior-admitted-operator"})).unwrap();
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: workspace.clone(),
    };
    let mut before_restart = ProviderOperationStore::open(&database).await.unwrap();
    before_restart
        .record_provider_launch(
            &ProviderSessionRecord {
                target: target.clone(),
                working_directory: fixture_root
                    .path()
                    .display()
                    .to_string()
                    .try_into()
                    .unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: caller.clone(),
                approver: caller,
                updated_at_ms: clock.utc_now().timestamp_millis(),
                resume: Default::default(),
            },
            &attachment,
            &ProviderRegistrationLaunch {
                agent_program: switchboard_session_store::StoredHarness::Claude,
                session_kind: switchboard_session_store::StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    let old_reply = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: String::from(target.session_id.clone()).try_into().unwrap(),
                workspace_id: Some(workspace),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    }) = old_reply
    else {
        panic!("the previous Host's Register must have committed");
    };
    before_restart.close().await.unwrap();

    let custody = fixture_session_key_custody(enrolled.root());
    let host = HostConversationFixture::start(
        fixture_root.path(),
        &mac.system,
        clock.clone(),
        custody.clone(),
    )
    .await;
    let mut changed = host.store.lock().await.subscribe_commits();
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;
    let binding = loop {
        if let Some(ProviderRegistrationState::Registered { binding, .. }) = host
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
        {
            break binding;
        }
        changed.changed().await.unwrap();
    };
    assert_eq!(binding.central_session_id, central_session_id);
    let sealer =
        codex_router_secret_store::session_secret_sealer::SessionSecretSealer::load(&custody)
            .await
            .unwrap();
    let context = codex_router_secret_store::session_secret_sealer::SessionSecretContext::new(
        enrolled.address.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        &String::from(target.session_id.clone()),
        central_session_id.as_str(),
    )
    .unwrap();
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(fixture_root.path())
            .await
            .unwrap();
    let stored_cred = credentials
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("recovered session credential must exist in credentials.sqlite");
    let renewed = sealer.open(&context, stored_cred.sealed_secret()).unwrap();
    credentials.close().await.unwrap();
    assert!(renewed.expose_secret() != secret.expose_secret());
    assert!(
        !fixture_root.path().join("provider.json").exists(),
        "recovery must not send session/new"
    );

    let end = calls
        .call_on::<EndFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: central_session_id.clone(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            },
            clock
                .monotonic_now()
                .after(std::time::Duration::from_secs(5)),
        )
        .await;
    let CentralWorkOutcome::Answered(EndFleetSessionReply::Settled { settlement, .. }) = end else {
        panic!("Central must settle the recovered session");
    };
    let next_sweep = clock
        .monotonic_now()
        .after(std::time::Duration::from_secs(30));
    clock.not_due_check_now(next_sweep).await;
    clock.advance(std::time::Duration::from_secs(30)).unwrap();
    loop {
        if let Some(ProviderRegistrationState::Ended { ending, .. }) = host
            .store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap()
        {
            assert_eq!(
                ending,
                ProviderSessionEnding::Settled {
                    central_session_id,
                    settlement: serde_json::from_value(serde_json::to_value(settlement).unwrap())
                        .unwrap(),
                }
            );
            break;
        }
        changed.changed().await.unwrap();
    }
    assert!(
        host.store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .is_none()
    );
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
