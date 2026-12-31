//! Observe one shared controller across automatic visit kinds.
use super::*;
use futures_util::future::BoxFuture;
use std::sync::atomic::{AtomicUsize, Ordering};
use switchboard_harness_controller::external_provider_supervisor::sleeping_recipient::{
    LocalRecipient, LookupFailed, ManagedRecipient, SleepingDelivery, SleepingRecipientPort,
};
struct Observed {
    ports: Arc<SleepingPorts>,
    checks: AtomicUsize,
    joined: Notify,
    loads: AtomicUsize,
    first: Option<ProviderSessionLoadOutcome>,
}
impl SleepingRecipientPort for Observed {
    fn lookup<'a>(
        &'a self,
        session: &'a workspace_ids::SessionRef,
    ) -> BoxFuture<'a, Result<Option<LocalRecipient>, LookupFailed>> {
        self.ports.lookup(session)
    }
    fn desired_state<'a>(
        &'a self,
        session: &'a workspace_ids::SessionRef,
    ) -> BoxFuture<'a, Result<Option<SessionDesiredState>, LookupFailed>> {
        Box::pin(async move {
            let result = self.ports.desired_state(session).await;
            if self.checks.fetch_add(1, Ordering::SeqCst) == 1 {
                self.joined.notify_one();
            }
            result
        })
    }
    fn load<'a>(&'a self, target: &'a SessionRef) -> BoxFuture<'a, ProviderSessionLoadOutcome> {
        if self.loads.fetch_add(1, Ordering::SeqCst) == 0
            && let Some(first) = &self.first
        {
            return Box::pin(std::future::ready(first.clone()));
        }
        self.ports.load(target)
    }
}

#[tokio::test]
async fn concurrent_notice_and_wake_join_one_detached_restore() {
    let (recipient, _, request) = pane_recipient().await;
    let ports = Arc::new(Observed {
        ports: recipient.loader(),
        checks: AtomicUsize::new(0),
        joined: Notify::new(),
        loads: AtomicUsize::new(0),
        first: None,
    });
    let supervisor = &recipient.rig.supervisor;
    let gate = &recipient.rig.ownership;
    let (notice, wake, ()) = tokio::join!(
        supervisor.sleeping_recipient(ports.clone(), &request.session, SleepingDelivery::Notice),
        supervisor.sleeping_recipient(ports.clone(), &request.session, SleepingDelivery::Wake),
        async {
            gate.arrived.notified().await;
            ports.joined.notified().await;
            gate.release.notify_one();
        }
    );
    assert_eq!(notice, wake);
    assert_eq!(notice, ManagedRecipient::Live(recipient.rig.target.clone()));
    assert_eq!(ports.loads.load(Ordering::SeqCst), 1);
    recipient.finish(&["session/load"]).await;
}

#[tokio::test]
async fn only_a_definite_rejection_backs_off_automatic_visits() {
    use crate::provider_acp_session_loading::ProviderSessionLoadRejection;
    use std::time::Duration;
    for explicit in [false, true] {
        let (recipient, _, request) = pane_recipient().await;
        let rig = &recipient.rig;
        let ports = Arc::new(Observed {
            ports: recipient.loader(),
            checks: AtomicUsize::new(0),
            joined: Notify::new(),
            loads: AtomicUsize::new(0),
            first: Some(ProviderSessionLoadOutcome::Rejected {
                phase: RestorePhase::Attempted,
                reason: ProviderSessionLoadRejection::SessionNotFound {
                    code: -32002,
                    correlation_id: "019c0000-0000-7000-8000-00000000aa13"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                },
            }),
        });
        let visit = |delivery| {
            rig.supervisor
                .sleeping_recipient(ports.clone(), &request.session, delivery)
        };
        assert_eq!(
            visit(SleepingDelivery::Wake).await,
            ManagedRecipient::Missing
        );
        rig.clock.advance(Duration::from_secs(119)).unwrap();
        assert_eq!(
            visit(SleepingDelivery::Notice).await,
            ManagedRecipient::Waiting
        );
        assert_eq!(
            visit(SleepingDelivery::Wake).await,
            ManagedRecipient::Waiting
        );
        assert_eq!(ports.loads.load(Ordering::SeqCst), 1);
        rig.ownership.release.notify_one();
        if explicit {
            assert_eq!(
                ensure_provider_session_loaded(
                    &rig.supervisor,
                    &rig.store,
                    rig.ownership.as_ref(),
                    &rig.target,
                    LoadPolicy::MayLoad
                )
                .await,
                ProviderSessionLoadOutcome::Ready
            );
        } else {
            rig.clock.advance(Duration::from_secs(1)).unwrap();
        }
        assert_eq!(
            visit(SleepingDelivery::Wake).await,
            ManagedRecipient::Live(rig.target.clone())
        );
        assert_eq!(
            ports.loads.load(Ordering::SeqCst),
            if explicit { 1 } else { 2 }
        );
        recipient.finish(&["session/load"]).await;
    }
}

#[tokio::test]
async fn an_inconclusive_preflight_can_be_retried_immediately() {
    let (recipient, _, request) = pane_recipient().await;
    let rig = &recipient.rig;
    let ports = Arc::new(Observed {
        ports: recipient.loader(),
        checks: AtomicUsize::new(0),
        joined: Notify::new(),
        loads: AtomicUsize::new(0),
        first: Some(ProviderSessionLoadOutcome::Unavailable {
            phase: RestorePhase::Preflight,
            reason: "uncertain".into(),
        }),
    });
    assert_eq!(
        rig.supervisor
            .sleeping_recipient(ports.clone(), &request.session, SleepingDelivery::Notice)
            .await,
        ManagedRecipient::Waiting
    );
    rig.ownership.release.notify_one();
    assert_eq!(
        rig.supervisor
            .sleeping_recipient(ports.clone(), &request.session, SleepingDelivery::Wake)
            .await,
        ManagedRecipient::Live(rig.target.clone())
    );
    assert_eq!(ports.loads.load(Ordering::SeqCst), 2);
    recipient.finish(&["session/load"]).await;
}
