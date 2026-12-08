//! Focused Host adapter tests for `provider_cache_warm` composition and wire translation.
use super::*;
use collaboration_protocol::{EndpointId, SessionRef};
use collaboration_runtime::provider_cache_warm::WarmPromptFuture;
use router_clock::ManualClock;
use session_event_model::InputId;
use tokio_util::sync::CancellationToken;

struct NoopSubmitter;

impl WarmPromptSubmitter for NoopSubmitter {
    fn submit_warm_prompt(
        &self,
        _target: SessionRef,
        _run: WarmRun,
        _input_id: InputId,
        _fence: CancellationToken,
        _model: collaboration_runtime::provider_cache_warm::WarmModelFence,
    ) -> WarmPromptFuture<'_> {
        Box::pin(async { Ok(()) })
    }
}

fn endpoint() -> EndpointRef {
    EndpointRef {
        service_id: "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89"
            .to_owned()
            .try_into()
            .expect("service ID"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint ID"),
    }
}

fn on(every_minutes: u32, for_hours: u32) -> CacheWarmSetting {
    CacheWarmSetting {
        enabled: true,
        every_minutes,
        for_hours,
    }
}

#[tokio::test]
async fn standalone_warming_needs_an_enabled_setting_for_any_provider() {
    let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z".parse().expect("start time"),
    ));
    let submitter = Arc::new(NoopSubmitter);
    let build = |provider, setting| {
        ProviderCacheWarm::for_provider(
            provider,
            setting,
            endpoint(),
            clock.clone(),
            submitter.clone(),
            Arc::new(SessionModelLedger::default()),
        )
    };

    for provider in [
        ProviderKind::ClaudeCode,
        ProviderKind::Cursor,
        ProviderKind::Antigravity,
    ] {
        assert!(
            build(provider, Some(on(25, 4))).is_some(),
            "{provider:?} warms standalone when its setting is on"
        );
        assert!(
            build(
                provider,
                Some(CacheWarmSetting {
                    enabled: false,
                    ..on(25, 4)
                })
            )
            .is_none()
        );
        assert!(build(provider, None).is_none());
    }
}

#[test]
fn managed_fallback_is_the_local_setting_else_centrals_compiled_default() {
    let cadence = |minutes: u64, hours: u64| PolicyWarmCadence {
        every: Duration::from_secs(minutes * 60),
        keep_warm_for: Duration::from_secs(hours * 3600),
    };
    assert_eq!(
        managed_fallback(WarmHarness::Claude, None),
        Some(cadence(55, 4))
    );
    assert_eq!(
        managed_fallback(WarmHarness::Antigravity, None),
        Some(cadence(25, 4))
    );
    assert_eq!(managed_fallback(WarmHarness::Cursor, None), None);
    assert_eq!(managed_fallback(WarmHarness::Codex, None), None);
    assert_eq!(
        managed_fallback(WarmHarness::Cursor, Some(on(20, 2))),
        Some(cadence(20, 2)),
        "a configured Cursor setting warms"
    );
    assert_eq!(
        managed_fallback(
            WarmHarness::Claude,
            Some(CacheWarmSetting {
                enabled: false,
                ..on(55, 4)
            })
        ),
        None,
        "an explicit off wins over the default"
    );
}

#[tokio::test]
async fn every_provider_gets_a_managed_adapter() {
    let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(
        "2026-11-15T00:00:00Z".parse().expect("start time"),
    ));
    for provider in [
        ProviderKind::ClaudeCode,
        ProviderKind::Cursor,
        ProviderKind::Antigravity,
    ] {
        assert!(
            ProviderCacheWarm::for_managed_provider(
                provider,
                None,
                endpoint(),
                clock.clone(),
                Arc::new(NoopSubmitter),
                Arc::new(SessionModelLedger::default()),
            )
            .is_some(),
            "{provider:?}"
        );
    }
    assert_eq!(
        warm_harness_from_wire(&HarnessKind::Antigravity),
        Some(WarmHarness::Antigravity)
    );
}
