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
async fn off_and_cursor_get_none_in_standalone_mode() {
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
        )
    };

    assert!(build(ProviderKind::Cursor, Some(on(55, 8))).is_none());
    assert!(
        build(
            ProviderKind::ClaudeCode,
            Some(CacheWarmSetting {
                enabled: false,
                ..on(55, 8)
            })
        )
        .is_none()
    );
    assert!(build(ProviderKind::ClaudeCode, None).is_none());
    assert!(build(ProviderKind::ClaudeCode, Some(on(55, 8))).is_some());
}
