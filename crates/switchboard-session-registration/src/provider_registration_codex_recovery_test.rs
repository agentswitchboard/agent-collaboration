use std::cell::Cell;

use central_link_protocol::{CentralCall, CentralCallReply};
use collaboration_protocol::{ConversationCreateRequest, ProviderRequestedSettings, SessionRef};
use fleet_identity_protocol::{
    EndedSessionsPage, HarnessKind, RegisterFleetSessionReply, RegisterMode, SessionSecret,
    SessionStartEligibility,
};
use fleet_rpc::Envelope;
use router_clock::RuntimeClock;
use switchboard_message_system::{
    MessageSystemObservation, MessageSystemReason, MessageSystemStatus,
};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationRead,
    ProviderRegistrationState, ProviderSessionRecord, ProviderSessionResumeInputs, StoredHarness,
    StoredSessionKind,
};
use tokio::sync::watch;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    InteractiveAdmissionFailure, InteractiveAdmissionRequest, InteractiveHarness,
    registration_fixture::{
        CHILD_ID, OTHER_ID, PARENT_ID, RegistrationFixture, create_request, no_central_call,
        parent, session_ref,
    },
};

fn codex_target(id: &str) -> SessionRef {
    let mut target = session_ref(id);
    target.endpoint.endpoint_id = "codex-local".to_owned().try_into().unwrap();
    target
}

fn codex_record(
    request: ConversationCreateRequest,
    target: SessionRef,
    now_ms: i64,
) -> ProviderSessionRecord {
    ProviderSessionRecord {
        account_profile_id: None,
        target,
        working_directory: request.working_directory,
        requested_policy: request.requested_policy,
        created_by: request.created_by,
        approver: request.approver,
        updated_at_ms: now_ms,
        resume: ProviderSessionResumeInputs::default(),
        desired_state: Default::default(),
        antigravity_account_id: None,
    }
}

#[tokio::test]
async fn startup_recovers_a_launched_codex_session_and_validates_existing_bindings() {
    let fixture = RegistrationFixture::new().await;
    let registered = codex_target("already-registered-codex");
    let launched = codex_target("launch-interrupted-codex");
    let stopped = CancellationToken::new();
    {
        let registrar = fixture.open_registrar().await;
        fixture.record_registered_parent(&registrar).await;
        fixture
            .save_parent_credential(&registrar, None, "claude-local", false)
            .await;

        let mut request = create_request();
        request.endpoint = registered.endpoint.clone();
        request.settings = Some(ProviderRequestedSettings::default());
        let admitted = registrar
            .admit_session_start(request, parent(), None)
            .unwrap();
        let (request, prepared) = fixture
            .drive(registrar.prepare_start(admitted), |call| {
                let CentralCall::CheckSessionStartEligibility(call) = call else {
                    panic!("expected start eligibility");
                };
                assert_eq!(call.body.agent_program, HarnessKind::Codex);
                assert_eq!(call.body.execution.mode.as_str(), "auto");
                CentralCallReply::CheckSessionStartEligibility(Envelope {
                    target: call.target.clone(),
                    body: SessionStartEligibility::Eligible {
                        workspace_id: fixture.attachment.workspace_id.clone(),
                        binding: call.body.binding().unwrap(),
                    },
                })
            })
            .await
            .unwrap();
        let opening =
            prepared.with_record(move |target, now_ms| codex_record(request, target, now_ms));
        fixture
            .drive(
                opening.register_opening(registered.clone(), &stopped),
                |call| {
                    registered_reply(
                        call,
                        &fixture,
                        "already-registered-codex",
                        CHILD_ID,
                        RegisterMode::Initial {},
                    )
                },
            )
            .await
            .unwrap();

        registrar
            .store
            .lock()
            .await
            .record_provider_launch(
                &codex_record(create_request(), launched.clone(), registrar.now_ms()),
                &fixture.attachment,
                &ProviderRegistrationLaunch {
                    central_grant_origin: false,
                    agent_program: StoredHarness::Codex,
                    creator: ProviderRegistrationCreator::RouterOperator,
                    session_kind: StoredSessionKind::Ordinary {},
                },
            )
            .await
            .unwrap();
    }

    let registrar = fixture.open_registrar().await;
    let (_status, receiver) = watch::channel(MessageSystemObservation {
        status: MessageSystemStatus::Connected,
        reason: MessageSystemReason::NoReason,
    });
    let tasks = TaskTracker::new();
    registrar
        .start_reconciliation(
            receiver,
            stopped.clone(),
            &tasks,
            |error| panic!("unexpected startup retry: {error:?}"),
            |_| async { panic!("startup closed a recoverable session") },
        )
        .await
        .unwrap();
    tasks.close();

    let recovery_calls = Cell::new(0);
    let caught_up = Cell::new(false);
    let closed_walks = Cell::new(0);
    let first_sweep = fixture
        .clock
        .monotonic_now()
        .after(super::RECONCILE_INTERVAL);
    let completed = fixture
        .drive(
            async {
                // The separately scheduled watcher needs the in-process Central lane driven
                // until it has processed every startup duty and armed its next sweep.
                while !fixture.clock.has_not_due_check_now(first_sweep) && !tasks.is_empty() {
                    tokio::task::yield_now().await;
                }
                !tasks.is_empty()
            },
            |call| {
                if let CentralCall::ListClosedMachineSessions(call) = call {
                    closed_walks.set(closed_walks.get() + 1);
                    CentralCallReply::ListClosedMachineSessions(Envelope {
                        target: call.target.clone(),
                        body: fleet_identity_protocol::ClosedMachineSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    })
                } else if let CentralCall::EndedSessionsSince(call) = call {
                    caught_up.set(true);
                    CentralCallReply::EndedSessionsSince(Envelope {
                        target: call.target.clone(),
                        body: EndedSessionsPage {
                            sessions: vec![],
                            next: None,
                        },
                    })
                } else {
                    recovery_calls.set(recovery_calls.get() + 1);
                    registered_reply(
                        call,
                        &fixture,
                        "launch-interrupted-codex",
                        OTHER_ID,
                        RegisterMode::CrashRecovery {},
                    )
                }
            },
        )
        .await;
    stopped.cancel();
    tasks.wait().await;

    assert!(
        completed,
        "the startup watcher stopped before its first sweep"
    );
    assert!(caught_up.get());
    assert_eq!(closed_walks.get(), 1);
    assert_eq!(recovery_calls.get(), 1);
    let mut store = registrar.store.lock().await;
    for (target, central_id) in [
        (parent(), PARENT_ID),
        (registered, CHILD_ID),
        (launched.clone(), OTHER_ID),
    ] {
        assert!(matches!(
            store.provider_registration_state(&target).await.unwrap(),
            Some(ProviderRegistrationState::Registered { .. })
        ));
        let id = String::from(target.session_id.clone()).parse().unwrap();
        let Some(ProviderRegistrationRead::Readable(readable)) =
            store.lookup_provider_registration(&id).await.unwrap()
        else {
            panic!("startup left {target:?} withheld");
        };
        assert_eq!(readable.binding.central_session_id.as_str(), central_id);
    }
    drop(store);

    let interactive = registrar.interactive_sessions();
    let result = fixture
        .drive(
            interactive.admit(InteractiveAdmissionRequest {
                session: launched,
                harness: InteractiveHarness::Codex,
                workspace_id: fixture.attachment.workspace_id.clone(),
                approval_id: None,
            }),
            no_central_call,
        )
        .await;
    assert_eq!(result, Err(InteractiveAdmissionFailure::ManagedSession));
    assert_eq!(
        interactive
            .local_choice(
                &codex_target("direct-codex"),
                InteractiveHarness::Codex,
                None
            )
            .await
            .unwrap(),
        None
    );
}

fn registered_reply(
    call: &CentralCall,
    fixture: &RegistrationFixture,
    session: &str,
    central_id: &str,
    mode: RegisterMode,
) -> CentralCallReply {
    let CentralCall::RegisterFleetSession(call) = call else {
        panic!("expected registration for {session}");
    };
    assert_eq!(call.body.mode, mode);
    assert_eq!(call.body.agent_program, HarnessKind::Codex);
    assert_eq!(call.body.agent_session_id.as_str(), session);
    CentralCallReply::RegisterFleetSession(Envelope {
        target: call.target.clone(),
        body: RegisterFleetSessionReply::Registered {
            central_session_id: central_id.parse().unwrap(),
            address: workspace_ids::SessionRef {
                machine_id: fixture.attachment.machine_id.clone(),
                session_id: session.parse().unwrap(),
            },
            secret: SessionSecret::from_bytes(&[0x54; 32]),
        },
    })
}
