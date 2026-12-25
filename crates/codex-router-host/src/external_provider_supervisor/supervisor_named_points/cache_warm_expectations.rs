//! Binding and wake inputs, plus the clock-step suppression oracle.
#![expect(
    clippy::expect_used,
    reason = "Invalid fixture inputs must fail before a history runs."
)]
use super::cache_warm_history::{CacheWarmHistory, EVERY, sid};
use collaboration_protocol::{
    CodexGeneration, EndpointRef, ProviderBindingIdentity, ProviderCapabilities,
    ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderKind, ProviderRuntimeIdentity, ProviderTransport, SessionRef,
};
use collaboration_runtime::provider_cache_warm::WARM_PROMPT_TEXT;
use collaboration_runtime::provider_cache_warm::WarmRun;
use std::time::Duration;
use switchboard_message_custody::wake_handover::{self, WakeDeliveryRequest};
use uuid::Uuid;

pub(super) const MACHINE: &str = "019a0000-0000-7000-8000-000000000010";

pub(super) fn identity() -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: MACHINE.to_owned().try_into().expect("service"),
            endpoint_id: "antigravity-local".to_owned().try_into().expect("endpoint"),
        },
        binding_id: "antigravity-binding"
            .to_owned()
            .try_into()
            .expect("binding"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Antigravity.into(),
            runtime_name: "mock-antigravity".to_owned().try_into().expect("runtime"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: MACHINE.to_owned().try_into().expect("epoch"),
            generation: 1.try_into().expect("generation"),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}

pub fn wake_request(target: &SessionRef) -> WakeDeliveryRequest {
    WakeDeliveryRequest {
        message_id: Uuid::now_v7().to_string().parse().expect("message ID"),
        wake_id: Uuid::now_v7().to_string().parse().expect("wake ID"),
        target: workspace_ids::SessionRef {
            machine_id: MACHINE.parse().expect("machine"),
            session_id: sid(target).parse().expect("session"),
        },
        text: "fixture wake".to_owned().try_into().expect("wake text"),
        delivery: wake_handover::MessageDelivery::Auto,
        generation_guard: None,
    }
}

pub async fn assert_suppressed_at_clock_step(
    history: &mut CacheWarmHistory,
    quiet: &SessionRef,
    control: &SessionRef,
    no_policy: bool,
) {
    while history.lookups.try_recv().is_ok() {}
    while let Ok(frame) = history.host.provider_frames.try_recv() {
        history.check_frame(&frame);
    }
    history.prime(control).await;
    history
        .clock
        .advance(EVERY + Duration::from_secs(1))
        .expect("deadline step");
    let mut warmed_control = false;
    while !warmed_control {
        let frame = history
            .host
            .provider_frames
            .recv()
            .await
            .expect("warm provider receipt");
        history.check_frame(&frame);
        if frame.text.as_deref() == Some(WARM_PROMPT_TEXT) {
            assert_ne!(
                frame.session,
                sid(quiet),
                "I5/I7: suppressed session warmed"
            );
            warmed_control = frame.session == sid(control);
        }
    }
    while let Ok(frame) = history.host.provider_frames.try_recv() {
        history.check_frame(&frame);
        assert!(
            frame.session != sid(quiet) || frame.text.as_deref() != Some(WARM_PROMPT_TEXT),
            "I5/I7: suppressed session warmed"
        );
    }
    if no_policy {
        while let Ok(id) = history.lookups.try_recv() {
            assert_ne!(
                id,
                sid(quiet),
                "I5: unloaded session must not look up Central policy"
            );
        }
    }
}

impl CacheWarmHistory {
    pub fn wake_request(&self, target: &SessionRef) -> WakeDeliveryRequest {
        wake_request(target)
    }
    pub async fn assert_suppressed(
        &mut self,
        quiet: &SessionRef,
        control: &SessionRef,
        no_policy: bool,
    ) {
        assert_suppressed_at_clock_step(self, quiet, control, no_policy).await;
    }
    pub async fn assert_passive(&self, target: &SessionRef, run: WarmRun) {
        let before = self.host.supervisor.owner_session_snapshot_for_test(target);
        let spawn_count = self.host.spawn_count();
        let status_count = self.status_count();
        assert!(
            self.host.try_warm(target, run).await.is_err(),
            "I6: stale warm refused"
        );
        assert_eq!(self.host.spawn_count(), spawn_count, "I6: no spawn");
        assert_eq!(self.status_count(), status_count, "I6: no cli.status");
        assert_eq!(
            self.host
                .supervisor
                .owner_session_snapshot_for_test(target)
                .map(|snapshot| snapshot.owner),
            before.map(|snapshot| snapshot.owner),
            "I6: no phantom owner",
        );
    }
}

impl CacheWarmHistory {
    /// The fixed prelude consumes its own receipts. The generated steps start
    /// with freshly primed sessions and no outstanding submissions.
    pub fn begin_frame_history(&mut self) {
        while let Ok(frame) = self.host.provider_frames.try_recv() {
            self.check_frame(&frame);
        }
        self.warm_frames.clear();
        while self.host.warm_starts.try_recv().is_ok() {}
        while self.host.warm_completions.try_recv().is_ok() {}
    }

    /// Called after the current-thread scheduler has run the due timers.
    /// Every started submission must reach the peer and finish its exact turn,
    /// even when an unrelated foreground turn prevents a global task drain.
    pub async fn collect_warm_frames(
        &mut self,
        expected: &std::collections::BTreeSet<String>,
    ) -> Vec<String> {
        let mut started = std::collections::BTreeMap::new();
        while let Ok((target, input)) = self.host.warm_starts.try_recv() {
            assert!(
                started.insert(sid(&target), input).is_none(),
                "duplicate warm submission"
            );
        }
        assert_eq!(
            started.keys().collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>(),
            "warm submissions"
        );
        let mut pending = started.clone();
        while !pending.is_empty() {
            let (target, accepted) = self
                .host
                .warm_completions
                .recv()
                .await
                .expect("warm completion");
            assert!(
                accepted && pending.remove(&sid(&target)).is_some(),
                "unexpected warm completion for {target:?}"
            );
        }
        while !started.is_empty() {
            let event = self.owners.recv().await.expect("owner turn end");
            if let Some(ended) = event.snapshot.live_idle_ended_turn()
                && started.get(&event.session) == Some(&ended.input)
            {
                started.remove(&event.session);
            }
        }
        while let Ok(frame) = self.host.provider_frames.try_recv() {
            self.check_frame(&frame);
        }
        assert!(self.host.warm_completions.is_empty());
        std::mem::take(&mut self.warm_frames)
    }
}
