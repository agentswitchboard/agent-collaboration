#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Fail immediately if Central D99 policy resolution diverges."
)]
//! Exercises the real `CentralKeepWarmPolicyResolver` against a real `ProviderOperationStore`,
//! real `KeepWarmCoordinator`, real WebSocket link, real Tokio Central, and `ProviderCacheWarm`
//! on one injected `ManualClock` with zero wall-clock sleeps.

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
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use session_event_model::{InputId, SessionEvent, StopReason, TurnOutcome};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    HarnessKind, KeepWarmCoordinationPort, KeepWarmPolicyWire, KeepWarmRequest, KeepWarmScopeTarget,
};
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport,
    keep_warm_tool_port::KeepWarmCoordinator,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};
use tokio::sync::{Mutex, mpsc};

use super::{CentralKeepWarmPolicyResolver, KeepWarmPolicyResolver, PolicyResolveFuture};
use crate::{
    external_provider_supervisor::WarmRun,
    provider_cache_warm::{ProviderCacheWarm, WarmPromptFuture, WarmPromptSubmitter},
};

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
    ) -> WarmPromptFuture<'_> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        let _ = self.sent.send((target, input_id));
        Box::pin(async { Ok(()) })
    }
}

/// Observes every completed resolution from the real `CentralKeepWarmPolicyResolver`
/// without altering its behavior, so the test synchronizes deterministically without sleeps.
struct ObservedResolver {
    inner: Arc<CentralKeepWarmPolicyResolver>,
    resolved: mpsc::UnboundedSender<Option<KeepWarmPolicyWire>>,
}

impl KeepWarmPolicyResolver for ObservedResolver {
    fn resolve_policy<'a>(
        &'a self,
        target: SessionRef,
        harness: HarnessKind,
    ) -> PolicyResolveFuture<'a> {
        Box::pin(async move {
            let outcome = self.inner.resolve_policy(target, harness).await;
            let _ = self.resolved.send(outcome);
            outcome
        })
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn central_policy_resolver_drives_provider_cache_warm_over_real_central_link() {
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

    // Register a real Claude session with Central and persist its binding into ProviderOperationStore.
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
    let custody = MemoryDataKeyCustody::holding(PooledCredentialDataKey::from_bytes([0x42; 32]));
    let sealer = SessionSecretSealer::load(&custody).await.unwrap();
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        LOCAL_SESSION,
        central_session_id.as_str(),
    )
    .unwrap();
    let sealed = sealer
        .seal(
            &context,
            &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
        )
        .unwrap();
    let binding = ProviderSessionBinding::new(central_session_id.clone(), sealed).unwrap();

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
    let expected_enrollment = attachment.enrollment_id.clone();
    store.restrict_registered_reads(move |_, row_attachment| {
        row_attachment.enrollment_id == expected_enrollment
    });
    let store = Arc::new(Mutex::new(store));

    // Wire real ProviderCacheWarm + real CentralKeepWarmPolicyResolver + real KeepWarmCoordinator.
    let (tx, mut rx) = mpsc::unbounded_channel();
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
    )
    .unwrap();
    let warm_for_hook = Arc::clone(&warm);
    let coordinator = KeepWarmCoordinator::new(mac.system.central_calls(), clock.clone())
        .with_change_hook(Arc::new(move || {
            warm_for_hook.notify_policy_changed();
        }));
    let real_resolver = Arc::new(CentralKeepWarmPolicyResolver::new(
        coordinator.clone(),
        store.clone(),
    ));
    let (resolved_tx, mut resolved_rx) = mpsc::unbounded_channel();
    warm.install_policy_resolver(Arc::new(ObservedResolver {
        inner: Arc::clone(&real_resolver),
        resolved: resolved_tx,
    }));

    // 1. Unregistered session resolves None (graceful fallback).
    let unregistered = SessionRef {
        endpoint: endpoint.clone(),
        session_id: UNREGISTERED_SESSION.to_owned().try_into().unwrap(),
    };
    assert_eq!(
        real_resolver
            .resolve_policy(unregistered, HarnessKind::Claude)
            .await,
        None
    );

    // 2. Registered Claude session resolves compiled 55m/8h default from Central.
    assert_eq!(
        real_resolver
            .resolve_policy(target.clone(), HarnessKind::Claude)
            .await,
        Some(KeepWarmPolicyWire::Enabled {
            every_minutes: 55,
            for_hours: 8,
        })
    );

    // 3. End a real turn -> arms at 55m default.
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
        Some(KeepWarmPolicyWire::Enabled {
            every_minutes: 55,
            for_hours: 8,
        })
    );
    let default_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(55 * 60))
        .unwrap();
    clock.not_due_check_now(default_deadline).await;

    // 4. Override cadence on Central to 4m/2h (inside the fixture link's 10m token window)
    //    -> change hook immediately re-arms the idle session to 4m!
    coordinator
        .run(KeepWarmRequest::Set {
            scope: KeepWarmScopeTarget::Session(central_session_id.clone()),
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyWire::Enabled {
                every_minutes: 4,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(KeepWarmPolicyWire::Enabled {
            every_minutes: 4,
            for_hours: 2,
        })
    );
    let override_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(override_deadline).await;

    // Advance 4m -> pre-submit re-verification queries live Central, then warm prompt fires!
    clock.advance(Duration::from_secs(4 * 60)).unwrap();
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(KeepWarmPolicyWire::Enabled {
            every_minutes: 4,
            for_hours: 2,
        })
    );
    let (sent_target, warm_input) = rx.recv().await.unwrap();
    assert_eq!(sent_target, target);

    // 5. Warm turn runs and ends; disable keep-warm on Central -> suppresses future warm prompts!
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
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(KeepWarmPolicyWire::Enabled {
            every_minutes: 4,
            for_hours: 2,
        })
    );
    let second_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(second_deadline).await;

    coordinator
        .run(KeepWarmRequest::Set {
            scope: KeepWarmScopeTarget::Session(central_session_id),
            harness: HarnessKind::Claude,
            policy: KeepWarmPolicyWire::Disabled {},
        })
        .await
        .unwrap();
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(KeepWarmPolicyWire::Disabled {})
    );

    clock.advance(Duration::from_secs(4 * 60)).unwrap();
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(
        rx.try_recv().is_err(),
        "Central Disabled override must suppress further warm prompts"
    );
    assert_eq!(submitter.attempts.load(Ordering::SeqCst), 1);

    warm.shutdown().await;
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
