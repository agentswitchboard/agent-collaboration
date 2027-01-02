//! Drive both managed tiers from a saved registration with no in-memory owner.
use super::*;
use crate::{
    ManagedAcpNoticeAdapter,
    composite_wake_delivery::WakeTierOutcome,
    host_push_delivery::SleepingPorts,
    push_delivery_test_support::{claimed_notice, mail_target_for, wake_request_for},
};
use collaboration_protocol::ProviderKind;
use switchboard_message_custody::{
    handover::NoticeWriteOutcome,
    handover_notice::{ManagedNoticePort, NoticeDeferred},
    wake_handover::{MessageDelivery, MessageRefusal, WakeHandoverOutcome},
};
use switchboard_rex_delivery::{
    binding_registry::RexBindingRegistry,
    domain::RexInteractiveHarness,
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
};

struct Recipient {
    rig: LoadRig,
    loader: SleepingPorts,
}
impl Recipient {
    async fn start(kind: ProviderKind, error: Option<i32>) -> Self {
        let program = match kind {
            ProviderKind::Codex => StoredCredentialHarness::Codex,
            ProviderKind::ClaudeCode => StoredCredentialHarness::Claude,
            ProviderKind::Antigravity => StoredCredentialHarness::Antigravity,
            ProviderKind::Cursor => StoredCredentialHarness::Cursor,
        };
        let rig = LoadRig::with_agent(false, true, kind, error).await;
        assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
        let mut credentials = CredentialsStore::open_in_directory(rig.root.path())
            .await
            .unwrap();
        let write = SessionCredentialWrite::new(
            central(),
            MACHINE.parse().unwrap(),
            ORG.to_owned(),
            ENROLLMENT.to_owned(),
            WORKSPACE.parse().unwrap(),
            program,
            String::from(rig.target.endpoint.service_id.clone()),
            String::from(rig.target.endpoint.endpoint_id.clone()),
            SESSION.parse().unwrap(),
            vec![1, 2, 3, 4],
        )
        .unwrap();
        credentials
            .save_session_credential(&write, rig.clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        let slot = Arc::new(OnceLock::from(Arc::new(Mutex::new(credentials))));

        let loader = SleepingPorts {
            supervisor: rig.supervisor.clone(),
            credentials: slot,
            store: Arc::downgrade(&rig.store),
            ownership: rig.ownership.clone(),
        };
        Self { rig, loader }
    }
    fn loader(&self) -> Arc<SleepingPorts> {
        Arc::new(self.loader.clone())
    }
    fn notice(&self) -> ManagedAcpNoticeAdapter {
        ManagedAcpNoticeAdapter::new(self.rig.supervisor.clone(), MACHINE.parse().unwrap())
            .with_loader(Some(self.loader()))
    }
    async fn wake(&self, delivery: MessageDelivery) -> WakeTierOutcome {
        let tier = self.rig.supervisor.wake_tier_with_loader(
            MACHINE.parse().unwrap(),
            "Build Mac".to_owned().try_into().unwrap(),
            Some(self.loader()),
        );
        let mut request = wake_request_for(SESSION, delivery);
        request.target = mail_target_for(MACHINE, SESSION);
        tier.offer_wake(&request).await
    }
    async fn finish(self, methods: &[&str]) {
        if methods.contains(&"session/prompt") {
            self.rig
                .supervisor
                .session_owner_for(&self.rig.target)
                .unwrap()
                .snapshots()
                .wait_for(|snapshot| snapshot.last_live_turn.is_some())
                .await
                .unwrap();
        }
        self.rig.supervisor.shutdown().await.unwrap();
        let wire = self.rig.root.path().join("wire.jsonl");
        if methods.is_empty() {
            assert!(!wire.exists());
            return;
        }
        let frames = std::fs::read_to_string(wire).unwrap();
        let actual: Vec<_> = frames
            .lines()
            .map(|s| {
                let frame: serde_json::Value = serde_json::from_str(s).unwrap();
                assert_eq!(frame["params"]["sessionId"], SESSION);
                frame["method"].as_str().unwrap().to_owned()
            })
            .collect();
        assert_eq!(actual, methods);
    }
}

#[tokio::test]
async fn first_notice_or_wake_restores_and_delivers_to_the_saved_session() {
    for kind in [ProviderKind::ClaudeCode, ProviderKind::Antigravity] {
        for wake in [true, false] {
            let recipient = Recipient::start(kind, None).await;
            recipient.rig.ownership.release.notify_one();
            if wake {
                let outcome = recipient.wake(MessageDelivery::Auto).await;
                assert!(
                    matches!(
                        outcome,
                        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
                    ),
                    "{outcome:?}"
                );
            } else {
                let target = mail_target_for(MACHINE, SESSION);
                let (notice, _authority) = claimed_notice(&recipient.rig.clock, target.clone());
                let run = recipient.notice().ready(&target).await.unwrap();
                let outcome = run.offer(notice).await;
                assert!(
                    matches!(outcome, NoticeWriteOutcome::Written { .. }),
                    "{outcome:?}"
                );
            }
            recipient.finish(&["session/load", "session/prompt"]).await;
        }
    }
}

#[tokio::test]
async fn saved_closure_archive_and_sleeping_steer_never_start_a_load() {
    for change in [Some(SavedChange::Close), Some(SavedChange::Archive), None] {
        let recipient = Recipient::start(ProviderKind::Cursor, None).await;
        let (delivery, reason) = if let Some(change) = change {
            recipient.rig.save(change).await;
            assert!(matches!(
                recipient
                    .notice()
                    .ready(&mail_target_for(MACHINE, SESSION))
                    .await,
                Err(NoticeDeferred::NotOpen)
            ));
            (MessageDelivery::Auto, MessageRefusal::SessionClosed)
        } else {
            (MessageDelivery::Steer, MessageRefusal::CannotSteer)
        };
        assert_eq!(
            recipient.wake(delivery).await,
            WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Refused(reason)))
        );
        recipient.finish(&[]).await;
    }
}

#[tokio::test]
async fn only_exact_missing_session_refuses_a_wake() {
    for code in [-32002, -32041, -32603, -32601] {
        let recipient = Recipient::start(ProviderKind::Cursor, Some(code)).await;
        recipient.rig.ownership.release.notify_one();
        let expected = if code == -32002 {
            WakeHandoverOutcome::Refused(MessageRefusal::UnknownSession)
        } else {
            WakeHandoverOutcome::Deferred
        };
        assert_eq!(
            recipient.wake(MessageDelivery::Auto).await,
            WakeTierOutcome::Handled(Ok(expected)),
            "{code}"
        );
        recipient
            .finish(if code == -32601 {
                &[]
            } else {
                &["session/load"]
            })
            .await;
    }
}

#[tokio::test]
async fn expiring_the_notice_visit_does_not_retire_the_restore() {
    let recipient = Recipient::start(ProviderKind::ClaudeCode, None).await;
    let runtime = crate::provider_test_support::fixture_runtime_for(
        &recipient.rig.supervisor,
        &recipient.rig.target.endpoint,
    )
    .unwrap();
    let (entered, release) = runtime.preparation_fixture.pause_restore();
    recipient.rig.ownership.release.notify_one();
    let adapter = recipient.notice();
    let target = mail_target_for(MACHINE, SESSION);
    let clock = &recipient.rig.clock;
    let visit = std::time::Duration::from_secs(2);
    {
        let mut first = Box::pin(router_clock::timeout(
            clock.as_ref(),
            visit,
            adapter.ready(&target),
        ));
        tokio::select! {
            result=&mut first=>panic!("visit ended before activation: {}",result.is_ok()),
            result=entered=>result.unwrap(),
        }
        clock.advance(visit).unwrap();
        assert!(first.await.is_err());
    }
    // A dropped load future would also release the load turn and let a
    // competitor take it before this provider's activation is complete.
    let mut competitor = Box::pin(
        recipient
            .rig
            .supervisor
            .session_load_turn(&recipient.rig.target),
    );
    assert!(futures_util::poll!(&mut competitor).is_pending());
    release.send(()).unwrap();
    competitor.await.end(None);
    recipient
        .rig
        .supervisor
        .session_owner_for(&recipient.rig.target)
        .unwrap()
        .snapshots()
        .wait_for(|s| matches!(s.lifecycle, SessionLifecycle::Live { .. }))
        .await
        .unwrap();
    let (notice, _authority) = claimed_notice(clock, target.clone());
    let run = adapter.ready(&target).await.unwrap();
    assert!(matches!(
        run.offer(notice).await,
        NoticeWriteOutcome::Written { .. }
    ));
    recipient.finish(&["session/load", "session/prompt"]).await;
}

#[tokio::test]
async fn shutdown_drains_an_abandoned_visit_even_if_terminal_preflight_never_replies() {
    let recipient = Recipient::start(ProviderKind::ClaudeCode, None).await;
    let adapter = recipient.notice();
    let target = mail_target_for(MACHINE, SESSION);
    tokio::select! {
        result = adapter.ready(&target) => panic!("unexpected readiness: {}", result.is_ok()),
        () = recipient.rig.ownership.arrived.notified() => {}
    }
    // The visit is gone. No preflight reply or clock advance can unblock shutdown.
    recipient.finish(&[]).await;
}

async fn pane_recipient() -> (Recipient, Arc<FakeRex>, RexBindRequest<'static>) {
    let recipient = Recipient::start(ProviderKind::Antigravity, None).await;
    let target = mail_target_for(MACHINE, SESSION);
    let fake = Arc::new(FakeRex::default());
    fake.state().name = "agy".into();
    let request = RexBindRequest {
        session: target,
        harness: RexInteractiveHarness::Antigravity,
        server: "unix:///private/test-rex.sock",
        block: "block:019c0000-0000-7000-8000-00000000aa08",
        peer_uid: 501,
        peer_pid: 41,
    };
    (recipient, fake, request)
}

fn install_terminal(recipient: &mut Recipient, services: RexServices) {
    recipient.rig.ownership.release.notify_one();
    let terminal = crate::live_session_ownership_check::TerminalOwnership {
        peer: recipient.rig.ownership.clone(),
        terminal: OnceLock::new(),
    };
    assert!(
        terminal
            .terminal
            .set((
                MACHINE.parse().unwrap(),
                Arc::new(crate::live_session_ownership_check::RexTerminal(services))
            ))
            .is_ok()
    );
    recipient.loader.ownership = Arc::new(terminal);
}

#[tokio::test]
async fn unreadable_rex_store_defers_then_recovers_to_a_live_terminal_without_loading() {
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let mut services = RexServices {
        nudge_enabled: true,
        registry: RexBindingRegistry::new(fake.clone()),
        delivery: fake.clone(),
        process: fake.clone(),
        admission: fake.clone(),
        open_chat: fake.clone(),
        clock: recipient.rig.clock.clone(),
    };
    RexBindingRegistrar {
        services: services.clone(),
    }
    .bind(request)
    .await
    .unwrap();
    services.registry = RexBindingRegistry::new(fake.clone());
    install_terminal(&mut recipient, services);
    fake.state().failure = Some("load");
    assert!(matches!(
        recipient.notice().ready(&target).await,
        Err(NoticeDeferred::WaitingForSession)
    ));
    assert_eq!(
        recipient.wake(MessageDelivery::Auto).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
    fake.state().failure = None;
    assert!(matches!(
        recipient.notice().ready(&target).await,
        Err(NoticeDeferred::NotOpen)
    ));
    assert_eq!(
        recipient.wake(MessageDelivery::Auto).await,
        WakeTierOutcome::NotMine
    );
    recipient.finish(&[]).await;
}

#[path = "sleeping_terminal_test.rs"]
mod terminal;

#[path = "sleeping_visits_test.rs"]
mod visits;
