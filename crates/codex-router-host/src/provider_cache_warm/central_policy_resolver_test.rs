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
    session_owner::{ConnectionEpoch, OwnerAddress, OwnerIncarnation},
};
use router_clock::{ClockNow, ManualClock};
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
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationRead, ProviderSessionBinding, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use super::CentralKeepWarmPolicyResolver;
use crate::provider_cache_warm::{
    ProviderCacheWarm, WarmPolicyResolver, WarmPromptSubmitter, WarmRun,
};
use collaboration_runtime::provider_cache_warm::{
    WarmHarness, WarmPolicyLookup, WarmPolicyResolveFuture, WarmPromptFuture,
    WarmPromptRefusalReason, WarmSessionScope,
};
use provider_session_machines::{
    session_setting_machine::SettingValueId, session_warm_machine::WarmCadence as PolicyWarmCadence,
};

#[path = "central_policy_resolver_test/confirmed_model.rs"]
mod confirmed_model;
#[path = "central_policy_resolver_test/owed_work_test.rs"]
mod owed_work;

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
        _previous_pings: u32,
        input_id: InputId,
        fence: CancellationToken,
        _model: collaboration_runtime::provider_cache_warm::WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if fence.is_cancelled() {
                return Err(WarmPromptRefusalReason::SessionBusy);
            }
            let _ = self.sent.send((target, input_id));
            Ok(())
        })
    }
}

struct ObservedResolver {
    push: bool,
    inner: Arc<CentralKeepWarmPolicyResolver>,
    resolved: mpsc::UnboundedSender<Option<Option<PolicyWarmCadence>>>,
}

impl WarmPolicyResolver for ObservedResolver {
    fn owed_retry_wake(&self) -> Option<futures_util::stream::BoxStream<'static, ()>> {
        self.inner.owed_retry_wake()
    }

    fn changes(
        &self,
    ) -> Option<
        futures_util::stream::BoxStream<
            'static,
            Option<collaboration_runtime::provider_cache_warm::WarmChangeScope>,
        >,
    > {
        if self.push {
            self.inner.changes()
        } else {
            None
        }
    }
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

fn cadence(every_minutes: u64, max_pings: u64) -> PolicyWarmCadence {
    PolicyWarmCadence {
        every: Duration::from_secs(every_minutes * 60),
        max_pings: u32::try_from(max_pings).unwrap(),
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
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        endpoint_id: EndpointId::try_from("claude-local".to_owned())
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
    }
}

fn fixture_run() -> WarmRun {
    let id = uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_d911);
    WarmRun {
        owner_seq: 1,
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

include!("keep_warm_link_fixture_test.rs");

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
                    max_pings: 2,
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
    drop(fut);
    assert_eq!(
        drop_hits.load(Ordering::SeqCst),
        1,
        "dropping a committed in-flight keep-warm write future must fire local invalidation"
    );

    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    clock.wait_until_dropped(armed_4m_wait_id).await;
    assert!(
        clock.wait_registrations_since(0)[armed_4m_wait_id].dropped,
        "original 4m FireWarm wait registration must be dropped before advancing the clock"
    );

    clock.advance(Duration::from_secs(600)).unwrap();
    assert!(clock.monotonic_now() > armed_4m_deadline);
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
            desired_state: Default::default(),
            antigravity_account_id: None,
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
            central_grant_origin: false,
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

#[tokio::test]
async fn terminal_policy_requires_admission_before_accepting_central_cadence() {
    use collaboration_runtime::provider_cache_warm::TerminalWarmPolicyLookup;
    use switchboard_coordination_ports::keep_warm_tools::CentralSessionId;
    use switchboard_message_system::keep_warm_tool_port::{
        KeepWarmOperationFuture, LocalToCentralSessionLookup,
    };

    struct Admission(Option<CentralSessionId>);
    impl LocalToCentralSessionLookup for Admission {
        fn central_id<'a>(
            &'a self,
            address: &'a workspace_ids::SessionRef,
            link: &'a switchboard_message_system::RegisteredWorkLink,
        ) -> KeepWarmOperationFuture<'a, Option<CentralSessionId>> {
            assert_eq!(address.session_id.as_str(), LOCAL_SESSION);
            assert_eq!(address.machine_id, link.enrollment().machine_id);
            Box::pin(std::future::ready(Ok(self.0.clone())))
        }
    }
    let fixture = LiveKeepWarmFixture::with_push(true).await;
    assert_eq!(
        fixture
            .real_resolver
            .terminal_policy(&Admission(None), LOCAL_SESSION)
            .await,
        TerminalWarmPolicyLookup::Unavailable
    );
    let admitted = Admission(Some(fixture.central_session_id.clone()));
    assert_eq!(
        fixture
            .real_resolver
            .terminal_policy(&admitted, LOCAL_SESSION)
            .await,
        TerminalWarmPolicyLookup::Resolved(Some(cadence(55, 3)))
    );
    fixture.warm.shutdown().await;
    assert_eq!(fixture.mac.system.close().await, CloseReport::Closed);
    fixture.central.close().await.unwrap();
}
