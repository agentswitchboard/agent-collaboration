//! The model a session's owner confirmed reaches Central on the runtime
//! lookup: a model-specific owner override applies to the session only while
//! its owner snapshot confirms that model, over the real link and real Tokio
//! Central, and a model change re-resolves the session without a new turn.
use super::*;
use crate::session_owner_door::SessionOwnerSnapshotObserver as _;
use provider_session_machines::{
    ProviderSettingKind,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{ObservedSetting, SessionOwnerMachine, SessionSnapshot, SettingEvidence},
};
use std::collections::BTreeMap;
use switchboard_coordination_ports::keep_warm_tools::KeepWarmModelWire;

const OVERRIDDEN_MODEL: &str = "claude-opus-4.5";

/// A live owner snapshot whose model setting is `model`.
fn live_snapshot(model: ObservedSetting) -> SessionSnapshot {
    let run = fixture_run();
    let mut snapshot = SessionOwnerMachine::new(run.owner).snapshot();
    snapshot.lifecycle = SessionLifecycle::Live {
        generation: run.generation,
    };
    snapshot.settings = BTreeMap::from([(
        ProviderSettingKind::Model,
        SettingEvidence {
            value: model,
            cause: None,
        },
    )]);
    snapshot
}

async fn resolved_cadence(
    resolver: &CentralKeepWarmPolicyResolver,
    target: &SessionRef,
    confirmed_model: Option<&str>,
) -> Option<PolicyWarmCadence> {
    let WarmPolicyLookup::Resolved(resolved) = resolver
        .resolve_policy(
            target.clone(),
            WarmHarness::Claude,
            confirmed_model.map(|model| SettingValueId(model.to_owned())),
        )
        .await
    else {
        panic!("a registered Claude session resolves on a live link");
    };
    resolved.cadence
}

#[test]
fn a_coalesced_reload_clears_the_previous_generations_confirmed_model() {
    let (sent, _prompts) = mpsc::unbounded_channel();
    let warm = ProviderCacheWarm::for_managed_provider(
        ProviderKind::ClaudeCode,
        None,
        claude_endpoint(),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        Arc::new(RecordingSubmitter {
            attempts: AtomicUsize::new(0),
            sent,
        }),
        Arc::default(),
    )
    .expect("Claude has a warm adapter");
    let run = fixture_run();
    let not_live = SessionOwnerMachine::new(run.owner).snapshot();
    let model = SettingValueId(OVERRIDDEN_MODEL.to_owned());
    let confirmed = live_snapshot(ObservedSetting::Confirmed(model.clone()));
    warm.observe(LOCAL_SESSION, run.owner_seq, &not_live, &confirmed);
    assert_eq!(
        warm.model_ledger().model_for_local_session(LOCAL_SESSION),
        Some(model)
    );

    let mut reloaded = live_snapshot(ObservedSetting::Unknown);
    reloaded.lifecycle = SessionLifecycle::Live {
        generation: SessionGeneration::from_number(run.generation.number() + 1),
    };
    warm.observe(LOCAL_SESSION, run.owner_seq, &confirmed, &reloaded);

    assert_eq!(
        warm.model_ledger().model_for_local_session(LOCAL_SESSION),
        None
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_lookup_names_the_model_the_owner_confirmed() {
    // Arrange: the owner disables Claude on this machine for one model only.
    let fixture = LiveKeepWarmFixture::start().await;
    let LiveKeepWarmFixture {
        central,
        mac,
        target,
        store,
        wrong_ws_store,
        warm,
        coordinator,
        real_resolver,
        wrong_ws_resolver,
        mut resolved_rx,
        caller,
        ..
    } = fixture;
    drop(wrong_ws_resolver);
    drop(wrong_ws_store);
    coordinator
        .run(
            &caller,
            KeepWarmRequest::Set {
                scope: KeepWarmScopeInput::Machine { id: None },
                harness: HarnessKind::Claude,
                model: KeepWarmModelWire::normalize(OVERRIDDEN_MODEL).ok(),
                policy: KeepWarmPolicyWire::Disabled {},
            },
        )
        .await
        .unwrap();

    // The resolver names on the wire exactly the model it is asked about.
    assert_eq!(
        resolved_cadence(&real_resolver, &target, None).await,
        Some(cadence(55, 4)),
        "no model asks harness-wide, so the compiled default applies"
    );
    assert_eq!(
        resolved_cadence(&real_resolver, &target, Some(" Claude-Opus-4.5 ")).await,
        None,
        "the confirmed model, normalized for the wire, meets its disable"
    );

    // Act: the owner confirms the session runs that model, then a real turn ends.
    let not_live = SessionOwnerMachine::new(fixture_run().owner).snapshot();
    let confirmed = live_snapshot(ObservedSetting::Confirmed(SettingValueId(
        " Claude-Opus-4.5 ".to_owned(),
    )));
    let run = fixture_run();
    warm.observe(LOCAL_SESSION, run.owner_seq, &not_live, &confirmed);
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

    // Assert: the runtime's lookup carried the model, so the session is disabled.
    assert_eq!(resolved_rx.recv().await.unwrap(), Some(None));
    assert_eq!(
        warm.model_ledger().model_for_local_session(LOCAL_SESSION),
        Some(SettingValueId(" Claude-Opus-4.5 ".to_owned()))
    );

    // Act: the owner no longer knows the model.
    let unknown = live_snapshot(ObservedSetting::Unknown);
    warm.observe(LOCAL_SESSION, run.owner_seq, &confirmed, &unknown);

    // Assert: the change alone re-resolves the idle session, now harness-wide.
    assert_eq!(
        resolved_rx.recv().await.unwrap(),
        Some(Some(cadence(55, 4)))
    );
    assert_eq!(
        warm.model_ledger().model_for_local_session(LOCAL_SESSION),
        None
    );

    warm.shutdown().await;
    drop(real_resolver);
    drop(warm);
    drop(coordinator);
    assert_eq!(Arc::strong_count(&store), 1);
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
