#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exercises the real `CentralKeepWarmPolicyResolver` against a real `ProviderOperationStore`,
//! real `KeepWarmCoordinator` + `KeepWarmRuntimePolicyClient`, real WebSocket link, real Tokio
//! Central, and `ProviderCacheWarm` on one injected `ManualClock` with zero wall-clock sleeps
//! and verifies zero reference-cycle leaks after shutdown.

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use codex_router_secret_store::{
    data_key_custody::PooledCredentialDataKey,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
    test_support::MemoryDataKeyCustody,
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_protocol::{
    EndpointId, EndpointRef, ProviderKind, ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use fleet_identity_protocol::{RegisterFleetSession, RegisterFleetSessionReply};
use provider_session_machines::{
    SessionGeneration,
    cache_warm_policy::REMOTE_POLICY_POLL_INTERVAL,
    session_owner::{ConnectionEpoch, OwnerAddress, OwnerIncarnation},
};
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use session_event_model::{InputId, SessionEvent, StopReason, TurnOutcome};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    AdmittedLocalSession, HarnessKind, KeepWarmCoordinationPort, KeepWarmPolicyWire,
    KeepWarmRequest, KeepWarmScopeInput,
};
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport,
    keep_warm_tool_port::{KeepWarmCoordinator, KeepWarmRuntimePolicyClient},
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
    wake_tool_port::{LocalSessionCentralProof, LocalSessionProofProvider, WakeOperationFuture},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationRead, ProviderSessionBinding,
    ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use super::CentralKeepWarmPolicyResolver;
use crate::provider_cache_warm::{
    ProviderCacheWarm, WarmPolicyResolver, WarmPromptSubmitter, WarmRun,
};
use collaboration_runtime::provider_cache_warm::{
    WarmHarness, WarmPolicyLookup, WarmPolicyResolveFuture, WarmPromptFuture, WarmPromptRefused,
    WarmSessionScope,
};
use provider_session_machines::{
    cache_warm_policy::PolicyWarmCadence, session_setting_machine::SettingValueId,
};

#[path = "central_policy_resolver_test/confirmed_model.rs"]
mod confirmed_model;

const LOCAL_SESSION: &str = "central-d99-claude-session";
const UNREGISTERED_SESSION: &str = "unregistered-local-session";

struct RecordingSubmitter {
    attempts: AtomicUsize,
    sent: mpsc::UnboundedSender<(SessionRef, InputId)>,
}

impl WarmPromptSubmitter for RecordingSubmitter {
    fn submit_warm_prompt(
        &self,
        target: SessionRef,
        _run: WarmRun,
        input_id: InputId,
        fence: CancellationToken,
        _model: collaboration_runtime::provider_cache_warm::WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if fence.is_cancelled() {
                return Err(WarmPromptRefused);
            }
            let _ = self.sent.send((target, input_id));
            Ok(())
        })
    }
}

struct ObservedResolver {
    inner: Arc<CentralKeepWarmPolicyResolver>,
    resolved: mpsc::UnboundedSender<Option<Option<PolicyWarmCadence>>>,
}

impl WarmPolicyResolver for ObservedResolver {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: WarmHarness,
        confirmed_model: Option<SettingValueId>,
    ) -> WarmPolicyResolveFuture<'a> {
        Box::pin(async move {
            let outcome = self
                .inner
                .resolve_policy(target, harness, confirmed_model)
                .await;
            let cadence = match &outcome {
                WarmPolicyLookup::Resolved(policy) => Some(policy.cadence),
                WarmPolicyLookup::Unavailable { .. } => None,
            };
            let _ = self.resolved.send(cadence);
            outcome
        })
    }
}

fn cadence(every_minutes: u64, for_hours: u64) -> PolicyWarmCadence {
    PolicyWarmCadence {
        every: Duration::from_secs(every_minutes * 60),
        keep_warm_for: Duration::from_secs(for_hours * 3600),
    }
}

struct FixedProofProvider {
    organization_id: switchboard_coordination_ports::keep_warm_tools::OrganizationId,
    central_session_id: switchboard_coordination_ports::keep_warm_tools::CentralSessionId,
    secret: fleet_identity_protocol::SessionSecret,
}

impl LocalSessionProofProvider for FixedProofProvider {
    fn proof_for<'call>(
        &'call self,
        _caller: &'call AdmittedLocalSession,
    ) -> WakeOperationFuture<'call, Option<LocalSessionCentralProof>> {
        let proof = LocalSessionCentralProof {
            organization_id: self.organization_id.clone(),
            central_session_id: self.central_session_id.clone(),
            secret: self.secret.clone(),
        };
        Box::pin(async move { Ok(Some(proof)) })
    }
}

fn claude_endpoint() -> EndpointRef {
    EndpointRef {
        service_id: "019f0000-0000-7000-8000-00000000d910"
            .to_owned()
            .try_into()
            .unwrap(),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).unwrap(),
    }
}

fn fixture_run() -> WarmRun {
    let id = uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_d911);
    WarmRun {
        owner: OwnerAddress {
            incarnation: OwnerIncarnation(id),
            connection_epoch: ConnectionEpoch(id),
        },
        generation: SessionGeneration::UNTRACKED,
    }
}

struct LiveKeepWarmFixture {
    clock: Arc<ManualClock>,
    central: collaboration_central_tokio::test_support::MachineLinkFixture,
    mac: switchboard_message_system::test_support::RunningFixtureMac,
    _enrolled: EnrolledFixtureMac,
    central_session_id: switchboard_coordination_ports::keep_warm_tools::CentralSessionId,
    endpoint: EndpointRef,
    target: SessionRef,
    wrong_ws_target: SessionRef,
    store: Arc<Mutex<ProviderOperationStore>>,
    wrong_ws_store: Arc<Mutex<ProviderOperationStore>>,
    submitter: Arc<RecordingSubmitter>,
    rx: mpsc::UnboundedReceiver<(SessionRef, InputId)>,
    warm: Arc<ProviderCacheWarm>,
    proof_provider: Arc<dyn LocalSessionProofProvider>,
    coordinator: KeepWarmCoordinator,
    real_resolver: Arc<CentralKeepWarmPolicyResolver>,
    wrong_ws_resolver: CentralKeepWarmPolicyResolver,
    resolved_rx: mpsc::UnboundedReceiver<Option<Option<PolicyWarmCadence>>>,
    caller: AdmittedLocalSession,
}

impl LiveKeepWarmFixture {
    async fn start() -> Self {
        let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let enrolled = EnrolledFixtureMac::enroll(
            central.root_path(),
            LOCAL_SESSION,
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| {
                let central = &central;
                async move {
                    let (enrollment, token) = central
                        .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000d912")
                        .await
                        .unwrap();
                    central
                        .allow_session_workspace(machine.as_str())
                        .await
                        .unwrap();
                    (
                        enrollment.parse().unwrap(),
                        switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
                    )
                }
            },
        )
        .await;
        let link_url = central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1);
        let mac = enrolled
            .start(
                DialAddress::test_loopback(&link_url).unwrap(),
                clock.clone(),
                Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
                None,
            )
            .await;

        let link = mac.system.central_calls().registered_link().unwrap();
        let enrollment = link.enrollment();
        let register_req: RegisterFleetSession = serde_json::from_value(json!({
            "agentSessionId": LOCAL_SESSION,
            "workspaceId": SESSION_WORKSPACE,
            "agentProgram": "claude",
            "sessionKind": {"kind": "ordinary"},
            "creator": {"kind": "routerOperator"},
            "mode": {"kind": "initial"},
        }))
        .unwrap();
        let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            secret,
            ..
        }) = mac
            .system
            .central_calls()
            .call_on::<RegisterFleetSessionRpc>(
                &link,
                enrollment.organization_id.clone(),
                register_req,
                clock.monotonic_now().after(Duration::from_secs(10)),
            )
            .await
        else {
            panic!("Central must register the session");
        };

        let endpoint = claude_endpoint();
        let target = SessionRef {
            endpoint: endpoint.clone(),
            session_id: LOCAL_SESSION.to_owned().try_into().unwrap(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: enrollment.machine_id.clone(),
            enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
            organization_id: enrollment.organization_id.as_str().parse().unwrap(),
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        };
        let custody =
            MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x42; 32]));
        let sealer = SessionSecretSealer::load(&custody).await.unwrap();
        let context = SessionSecretContext::new(
            attachment.machine_id.as_str(),
            attachment.enrollment_id.as_str(),
            LOCAL_SESSION,
            central_session_id.as_str(),
        )
        .unwrap();
        let _sealed = sealer
            .seal(
                &context,
                &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
            )
            .unwrap();
        let binding = ProviderSessionBinding::new(central_session_id.clone());

        let db_path = enrolled.root().join("provider-operations.sqlite");
        let mut store = ProviderOperationStore::open(&db_path).await.unwrap();
        let record = ProviderSessionRecord {
            working_directory: enrolled.root().display().to_string().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            target: target.clone(),
            updated_at_ms: clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        };
        let launch = ProviderRegistrationLaunch {
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        store
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        store
            .save_provider_registration(&target, &attachment, &binding, record.updated_at_ms)
            .await
            .unwrap();

        // Also persist a local record in a second store pointing at the SAME Central session +
        // harness but with a DIFFERENT workspace ID to independently prove workspace mismatch
        // rejection (provider_session_records enforces UNIQUE(central_session_id) per store).
        let wrong_ws_db_path = enrolled.root().join("provider-operations-wrong-ws.sqlite");
        let mut wrong_ws_store = ProviderOperationStore::open(&wrong_ws_db_path)
            .await
            .unwrap();
        let wrong_ws_target = SessionRef {
            endpoint: endpoint.clone(),
            session_id: "wrong-workspace-local".to_owned().try_into().unwrap(),
        };
        let wrong_ws_attachment = ProviderRegistrationAttachment {
            workspace_id: "019f0000-0000-7000-8000-00000000d9ff".parse().unwrap(),
            ..attachment.clone()
        };
        let wrong_ws_record = ProviderSessionRecord {
            target: wrong_ws_target.clone(),
            created_by: wrong_ws_target.clone().into(),
            approver: wrong_ws_target.clone().into(),
            ..record.clone()
        };
        wrong_ws_store
            .record_provider_launch(&wrong_ws_record, &wrong_ws_attachment, &launch)
            .await
            .unwrap();
        wrong_ws_store
            .save_provider_registration(
                &wrong_ws_target,
                &wrong_ws_attachment,
                &binding,
                wrong_ws_record.updated_at_ms,
            )
            .await
            .unwrap();
        let calls_for_wrong_ws = mac.system.central_calls();
        wrong_ws_store.restrict_registered_reads(move |_, row_attachment| {
            calls_for_wrong_ws.registered_link().is_ok_and(|live_link| {
                row_attachment.enrollment_id.as_str()
                    == live_link.enrollment().enrollment_id.as_str()
            })
        });
        let wrong_ws_store = Arc::new(Mutex::new(wrong_ws_store));
        // Mirror the production live-link read gate (`provider_registration_recovery.rs`):
        // sealed bindings become `Withheld` whenever the Central work link is down.
        let calls_for_store = mac.system.central_calls();
        store.restrict_registered_reads(move |_, row_attachment| {
            calls_for_store.registered_link().is_ok_and(|live_link| {
                row_attachment.enrollment_id.as_str()
                    == live_link.enrollment().enrollment_id.as_str()
            })
        });
        let store = Arc::new(Mutex::new(store));

        let (tx, rx) = mpsc::unbounded_channel();
        let submitter = Arc::new(RecordingSubmitter {
            attempts: AtomicUsize::new(0),
            sent: tx,
        });
        let warm = ProviderCacheWarm::for_managed_provider(
            ProviderKind::ClaudeCode,
            None,
            endpoint.clone(),
            clock.clone(),
            submitter.clone(),
            Arc::new(crate::provider_cache_warm::SessionModelLedger::default()),
        )
        .unwrap();
        let warm_weak = Arc::downgrade(&warm);
        let proof_provider: Arc<dyn LocalSessionProofProvider> = Arc::new(FixedProofProvider {
            organization_id: enrollment.organization_id.clone(),
            central_session_id: central_session_id.clone(),
            secret,
        });
        let coordinator = KeepWarmCoordinator::new(
            mac.system.central_calls(),
            Arc::clone(&proof_provider),
            clock.clone(),
        )
        .with_change_hook(Arc::new(move |notice| {
            if let Some(warm) = warm_weak.upgrade() {
                warm.notify_policy_changed(notice);
            }
        }));
        let runtime_client =
            KeepWarmRuntimePolicyClient::new(mac.system.central_calls(), clock.clone());
        let real_resolver = Arc::new(CentralKeepWarmPolicyResolver::new(
            runtime_client,
            Arc::downgrade(&store),
        ));
        let wrong_ws_resolver = CentralKeepWarmPolicyResolver::new(
            KeepWarmRuntimePolicyClient::new(mac.system.central_calls(), clock.clone()),
            Arc::downgrade(&wrong_ws_store),
        );
        let (resolved_tx, resolved_rx) = mpsc::unbounded_channel();
        warm.install_policy_resolver(Arc::new(ObservedResolver {
            inner: Arc::clone(&real_resolver),
            resolved: resolved_tx,
        }));
        let caller =
            AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
                machine_id: enrollment.machine_id.clone(),
                session_id: LOCAL_SESSION.parse().unwrap(),
            });
        Self {
            clock,
            central,
            mac,
            _enrolled: enrolled,
            central_session_id,
            endpoint,
            target,
            wrong_ws_target,
            store,
            wrong_ws_store,
            submitter,
            rx,
            warm,
            proof_provider,
            coordinator,
            real_resolver,
            wrong_ws_resolver,
            resolved_rx,
            caller,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn central_policy_resolver_drives_provider_cache_warm_over_real_central_link() {
    let LiveKeepWarmFixture {
        clock,
        central,
        mac,
        _enrolled,
        central_session_id,
        endpoint,
        target,
        wrong_ws_target,
        store,
        wrong_ws_store,
        submitter,
        mut rx,
        warm,
        proof_provider: _,
        coordinator,
        real_resolver,
        wrong_ws_resolver,
        mut resolved_rx,
        caller,
    } = LiveKeepWarmFixture::start().await;

    // 1. Unregistered session resolves Unavailable with no local scope.
    let unregistered = SessionRef {
        endpoint: endpoint.clone(),
        session_id: UNREGISTERED_SESSION.to_owned().try_into().unwrap(),
    };
    assert_eq!(
        real_resolver
            .resolve_policy(unregistered, WarmHarness::Claude, None)
            .await,
        WarmPolicyLookup::Unavailable { scope: None }
    );

    // 2. Registered Claude session resolves compiled 55m/8h default from Central (plus scope),
    //    and independently rejects BOTH mismatched harness AND mismatched workspace!
    assert!(
        matches!(
            real_resolver
                .resolve_policy(target.clone(), WarmHarness::Cursor, None)
                .await,
            WarmPolicyLookup::Unavailable { .. }
        ),
        "resolver must reject a reply whose harness conflicts with the observer's harness"
    );
    assert!(
        matches!(
            wrong_ws_resolver
                .resolve_policy(wrong_ws_target, WarmHarness::Claude, None)
                .await,
            WarmPolicyLookup::Unavailable { .. }
        ),
        "resolver must reject a reply whose workspace conflicts with local registration"
    );
    drop(wrong_ws_resolver);
    drop(wrong_ws_store);
    let WarmPolicyLookup::Resolved(resolved_default) = real_resolver
        .resolve_policy(target.clone(), WarmHarness::Claude, None)
        .await
    else {
        panic!("registered Claude session must resolve compiled default");
    };
    assert_eq!(resolved_default.cadence, Some(cadence(55, 4)));
    assert_eq!(
        resolved_default
            .scope
            .as_ref()
            .map(|s| s.central_session_id.as_str()),
        Some(central_session_id.as_str())
    );

    // 3. End a real turn -> arms 5m remote policy poll (since 55m > 5m poll interval).
    let run = fixture_run();
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnStarted {
            turn_id: "turn-1".to_owned(),
            input_id: InputId::new("real-1").unwrap(),
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnEnded {
            turn_id: "turn-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(Some(cadence(55, 4)))
    );
    let initial_poll = clock
        .monotonic_now()
        .checked_add(REMOTE_POLICY_POLL_INTERVAL)
        .unwrap();
    clock.not_due_check_now(initial_poll).await;

    // 4. Override cadence on Central to 4m/2h -> change hook immediately arms FireWarm at 4m!
    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Session {
                    id: central_session_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 4,
                    for_hours: 2,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(Some(cadence(4, 2))));
    let override_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(override_deadline).await;

    // Advance 4m -> pre-submit re-verification queries live Central, then warm prompt fires!
    clock.advance(Duration::from_secs(4 * 60)).unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(Some(cadence(4, 2))));
    let (sent_target, warm_input) = rx.recv().await.unwrap();
    assert_eq!(sent_target, target);

    // 5. Warm turn runs and ends; disable on Central -> deterministically switches to 5m PollPolicy
    //    (NOT 4m FireWarm) and submits zero further warm prompts!
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnStarted {
            turn_id: "warm-1".to_owned(),
            input_id: warm_input,
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnEnded {
            turn_id: "warm-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(Some(cadence(4, 2))));
    let second_fire = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(second_fire).await;

    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Session {
                    id: central_session_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Disabled {},
            },
        )
        .await
        .unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    // Deterministically observe that Disabled armed the 5m PollPolicy timer (not a 4m FireWarm!).
    let poll_after_disable = clock
        .monotonic_now()
        .checked_add(REMOTE_POLICY_POLL_INTERVAL)
        .unwrap();
    clock.not_due_check_now(poll_after_disable).await;

    // Advance past 4m to 5m -> PollPolicy wakes, re-confirms Disabled, zero warm prompts sent!
    clock.advance(REMOTE_POLICY_POLL_INTERVAL).unwrap();
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    assert!(rx.try_recv().is_err());
    assert_eq!(submitter.attempts.load(Ordering::SeqCst), 1);

    // 6. Shutdown and verify ZERO reference-cycle retention on `store`!
    warm.shutdown().await;
    drop(real_resolver);
    drop(warm);
    drop(coordinator);
    assert_eq!(
        Arc::strong_count(&store),
        1,
        "warm observer + resolver + coordinator must not retain ProviderOperationStore after shutdown"
    );
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropped_keep_warm_disable_write_disarms_armed_fire_timer_over_real_central_link() {
    let LiveKeepWarmFixture {
        clock,
        central,
        mac,
        _enrolled,
        central_session_id,
        endpoint: _,
        target,
        wrong_ws_target: _,
        store,
        wrong_ws_store,
        submitter,
        mut rx,
        warm,
        proof_provider,
        coordinator,
        real_resolver,
        wrong_ws_resolver,
        mut resolved_rx,
        caller,
    } = LiveKeepWarmFixture::start().await;
    drop(wrong_ws_resolver);
    drop(wrong_ws_store);

    // 1. Arm a real 4m/2h FireWarm deadline via Central override and real turn end.
    let run = fixture_run();
    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Session {
                    id: central_session_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Enabled {
                    every_minutes: 4,
                    for_hours: 2,
                },
            },
        )
        .await
        .unwrap();
    let enable_checkpoint = clock.wait_checkpoint();
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnStarted {
            turn_id: "turn-drop-1".to_owned(),
            input_id: InputId::new("real-drop-1").unwrap(),
        },
    );
    warm.observe_live_event(
        LOCAL_SESSION,
        run,
        &SessionEvent::TurnEnded {
            turn_id: "turn-drop-1".to_owned(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
        },
    );
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(Some(cadence(4, 2))));
    let armed_4m_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(armed_4m_deadline).await;
    let armed_4m_wait_id = clock
        .wait_registrations_since(enable_checkpoint)
        .into_iter()
        .find(|reg| reg.deadline == armed_4m_deadline)
        .expect("4m FireWarm timer must be registered before the dropped Disabled write")
        .id;
    assert!(
        !clock.wait_registrations_since(0)[armed_4m_wait_id].dropped,
        "4m FireWarm timer must still be active before the dropped Disabled write"
    );

    // 2. Advance 1s so post-drop timestamps are strictly distinct, dispatch a Disabled write
    //    over the real link, confirm Central committed Disabled, and DROP the caller future
    //    before reading the reply (simulating MCP client disconnect).
    clock.advance(Duration::from_secs(1)).unwrap();
    let drop_hits = Arc::new(AtomicUsize::new(0));
    let drop_hits_hook = Arc::clone(&drop_hits);
    let warm_for_drop = Arc::downgrade(&warm);
    let dropping_coordinator = KeepWarmCoordinator::new(
        mac.system.central_calls(),
        Arc::clone(&proof_provider),
        clock.clone(),
    )
    .with_change_hook(Arc::new(move |notice| {
        drop_hits_hook.fetch_add(1, Ordering::SeqCst);
        if let Some(warm) = warm_for_drop.upgrade() {
            warm.notify_policy_changed(notice);
        }
    }));
    let mut fut = dropping_coordinator.run(
        &caller,
        KeepWarmRequest::Set {
            scope: KeepWarmScopeInput::Session {
                id: central_session_id,
            },
            harness: HarnessKind::Claude,
            model: None,
            policy: KeepWarmPolicyWire::Disabled {},
        },
    );
    let _ = futures_util::future::poll_fn(|cx| {
        let _ = fut.as_mut().poll(cx);
        std::task::Poll::Ready(())
    })
    .await;
    loop {
        if matches!(
            real_resolver
                .resolve_policy(target.clone(), WarmHarness::Claude, None)
                .await,
            WarmPolicyLookup::Resolved(resolved) if resolved.cadence.is_none()
        ) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let drop_checkpoint = clock.wait_checkpoint();
    drop(fut);
    assert_eq!(
        drop_hits.load(Ordering::SeqCst),
        1,
        "dropping a committed in-flight keep-warm write future must fire local invalidation"
    );

    // 3. Observe the real warm cell refresh to Disabled, confirm the old 4m FireWarm wait
    //    was cancelled and dropped BEFORE advancing the clock, and confirm a FRESH post-drop
    //    5m PollPolicy wait was registered.
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    let poll_after_drop = clock
        .monotonic_now()
        .checked_add(REMOTE_POLICY_POLL_INTERVAL)
        .unwrap();
    clock.not_due_check_now(poll_after_drop).await;
    assert!(
        clock
            .wait_registrations_since(drop_checkpoint)
            .iter()
            .any(|reg| reg.deadline == poll_after_drop),
        "post-drop refresh must register a fresh 5m PollPolicy timer"
    );
    clock.wait_until_dropped(armed_4m_wait_id).await;
    assert!(
        clock.wait_registrations_since(0)[armed_4m_wait_id].dropped,
        "original 4m FireWarm wait registration must be dropped before advancing the clock"
    );

    // 4. Advance 5m in one step (strictly past the former 4m FireWarm deadline by 61s) so
    //    PollPolicy wakes while the link is still active: exactly one Disabled re-confirmation,
    //    zero stray 4m resolver lookup, and zero warm prompt submitted!
    clock.advance(REMOTE_POLICY_POLL_INTERVAL).unwrap();
    assert!(
        clock.monotonic_now() > armed_4m_deadline,
        "manual clock must advance strictly past the former 4m FireWarm deadline"
    );
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    assert!(
        resolved_rx.try_recv().is_err(),
        "cancelled 4m FireWarm timer must not produce a second resolver lookup"
    );
    assert!(
        rx.try_recv().is_err(),
        "former 4m FireWarm deadline must remain suppressed after dropped Disabled write"
    );
    assert_eq!(submitter.attempts.load(Ordering::SeqCst), 0);

    warm.shutdown().await;
    drop(dropping_coordinator);
    drop(real_resolver);
    drop(warm);
    drop(coordinator);
    assert_eq!(Arc::strong_count(&store), 1);
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resolver_preserves_verified_scope_when_live_work_link_is_down() {
    let LiveKeepWarmFixture {
        clock,
        central,
        mac,
        _enrolled,
        central_session_id,
        endpoint,
        target,
        wrong_ws_target: _,
        store,
        wrong_ws_store,
        submitter: _,
        rx: _,
        warm,
        proof_provider: _,
        coordinator,
        real_resolver,
        wrong_ws_resolver,
        resolved_rx: _,
        caller: _,
    } = LiveKeepWarmFixture::start().await;
    drop(wrong_ws_resolver);
    drop(wrong_ws_store);

    let live_enrollment = mac
        .system
        .central_calls()
        .registered_link()
        .expect("live link at startup")
        .enrollment()
        .clone();
    let expected_scope = WarmSessionScope {
        organization_id: live_enrollment.organization_id.as_str().to_owned(),
        workspace_id: SESSION_WORKSPACE.to_owned(),
        machine_id: live_enrollment.machine_id.as_str().to_owned(),
        central_session_id: central_session_id.as_str().to_owned(),
    };

    // Persist a foreign-enrollment session row to prove offline scope reads still reject
    // registrations belonging to another enrollment.
    let foreign_target = SessionRef {
        endpoint,
        session_id: "foreign-enrollment-local".to_owned().try_into().unwrap(),
    };
    {
        let mut locked = store.lock().await;
        let foreign_attachment = ProviderRegistrationAttachment {
            machine_id: live_enrollment.machine_id.clone(),
            enrollment_id: "019f0000-0000-7000-8000-00000000e999".parse().unwrap(),
            organization_id: live_enrollment.organization_id.as_str().parse().unwrap(),
            workspace_id: SESSION_WORKSPACE.parse().unwrap(),
        };
        let foreign_record = ProviderSessionRecord {
            working_directory: _enrolled.root().display().to_string().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: foreign_target.clone().into(),
            approver: foreign_target.clone().into(),
            target: foreign_target.clone(),
            updated_at_ms: clock.utc_now().timestamp_millis(),
            resume: Default::default(),
        };
        let launch = ProviderRegistrationLaunch {
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        };
        let foreign_binding =
            ProviderSessionBinding::new("019f0000-0000-7000-8000-00000000f999".parse().unwrap());
        locked
            .record_provider_launch(&foreign_record, &foreign_attachment, &launch)
            .await
            .unwrap();
        locked
            .save_provider_registration(
                &foreign_target,
                &foreign_attachment,
                &foreign_binding,
                foreign_record.updated_at_ms,
            )
            .await
            .unwrap();
    }

    // 1. Mid-read link drop: hold `store` lock while the live work link IS up, poll a live
    //    `resolve_policy` future once so it passes the initial `registered_link()` check and
    //    parks waiting on SQLite, then drop Central and wait until `registered_link()` fails
    //    before releasing `store`. Prove the resolver retries through the verified metadata-only
    //    path instead of returning `scope: None`!
    let hold_store = store.lock().await;
    let mut mid_drop_fut = real_resolver.resolve_policy(target.clone(), WarmHarness::Claude, None);
    let first_poll_pending = futures_util::future::poll_fn(|cx| {
        std::task::Poll::Ready(mid_drop_fut.as_mut().poll(cx).is_pending())
    })
    .await;
    assert!(
        first_poll_pending,
        "mid-read lookup must park on the locked SQLite store after passing registered_link()"
    );

    // Bring Central down and wait until the live work link drops so the production read gate
    // withholds sealed bindings (`ProviderRegistrationRead::Withheld`).
    central.close().await.unwrap();
    loop {
        if mac.system.central_calls().registered_link().is_err() {
            break;
        }
        tokio::task::yield_now().await;
    }
    drop(hold_store);
    assert_eq!(
        mid_drop_fut.await,
        WarmPolicyLookup::Unavailable {
            scope: Some(expected_scope.clone()),
        },
        "link drop during SQLite registration read must fall back to verified offline scope"
    );

    // 2. Steady-state offline read: sealed binding stays Withheld, local enrollment scope stays
    //    preserved, and foreign-enrollment rows are rejected.
    let local_id: workspace_ids::SessionId = LOCAL_SESSION.parse().unwrap();
    let gated_read = store
        .lock()
        .await
        .lookup_provider_registration(&local_id)
        .await
        .unwrap();
    assert!(
        matches!(gated_read, Some(ProviderRegistrationRead::Withheld(_))),
        "sealed registration binding must remain Withheld when the live Central work link is down"
    );

    assert_eq!(
        real_resolver
            .resolve_policy(target, WarmHarness::Claude, None)
            .await,
        WarmPolicyLookup::Unavailable {
            scope: Some(expected_scope),
        },
        "offline resolver must preserve verified local enrollment scope when work link is down"
    );
    assert_eq!(
        real_resolver
            .resolve_policy(foreign_target, WarmHarness::Claude, None)
            .await,
        WarmPolicyLookup::Unavailable { scope: None },
        "offline resolver must reject foreign-enrollment scope rows"
    );

    warm.shutdown().await;
    drop(real_resolver);
    drop(warm);
    drop(coordinator);
    assert_eq!(Arc::strong_count(&store), 1);
    assert_eq!(mac.system.close().await, CloseReport::Closed);
}
