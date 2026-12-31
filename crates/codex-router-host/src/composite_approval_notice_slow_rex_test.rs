//! While Rex takes ten seconds to write one line, neither the next approval notice, nor the ones
//! that a wake gave up, nor a wake itself wait for it, and all of them are told afterwards.

use std::{
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use collaboration_contracts::DeliveryFuture;
use futures_util::FutureExt as _;
use router_clock::ClockNow as _;
use switchboard_message_custody::wake_handover::{
    MessageDelivery, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverOutcome,
};
use switchboard_rex_delivery::{
    binding_registry::RexBindingRegistry,
    domain::{RexFallbackConfig, RexInteractiveHarness, RexNudgeKind},
    registrar::{RexBindRequest, RexBindingRegistrar, RexServices},
    test_support::FakeRex,
    worker::RexFallbackNudgeWorker,
};

use super::super::{Answer, CompositeWakeBridge, TerminalCheck};
use super::{
    ApprovalNoticeDeliveryPort as _, CompositeApprovalNoticeDeliveryPort, MACHINE, MockTerminal,
    StoredCredentialHarness, mail_target, manual_clock, resolved,
};
use crate::{
    LiveSessionOwnership, LiveSessionOwnershipCheck,
    composite_wake_delivery::{
        CompositeWakeDeliveryPort, WakeDeliveryTier, WakeDeliveryTiers, WakeTierFuture,
        WakeTierOutcome,
    },
    external_provider_supervisor::{ApprovalNoticeWakePort as _, TerminalPreLoadCheck},
    push_delivery_test_support::{ScriptedProof, supervisor_without_sessions, wake_request},
};

const REX_WRITE: Duration = Duration::from_secs(10);
const AT_ONCE: &str = "waited for the write in Rex";

struct Absent;
impl WakeDeliveryTier for Absent {
    fn offer_wake<'a>(&'a self, _: &'a WakeDeliveryRequest) -> WakeTierFuture<'a> {
        Box::pin(std::future::ready(WakeTierOutcome::NotMine))
    }
}
impl LiveSessionOwnershipCheck for Absent {
    fn check<'a>(
        &'a self,
        _: &'a collaboration_protocol::SessionRef,
    ) -> DeliveryFuture<'a, LiveSessionOwnership> {
        Box::pin(std::future::ready(Ok(LiveSessionOwnership::NotLive)))
    }
}

#[tokio::test]
async fn a_slow_rex_write_holds_up_neither_other_notices_nor_wakes() {
    let clock = manual_clock();
    let rex = Arc::new(FakeRex::default());
    rex.state().input_delay = Some((clock.clone(), REX_WRITE));
    rex.state().focused = false;
    let services = RexServices {
        nudge_enabled: true,
        registry: RexBindingRegistry::new(rex.clone()),
        delivery: rex.clone(),
        process: rex.clone(),
        admission: rex.clone(),
        open_chat: rex.clone(),
        clock: clock.clone(),
    };
    let target = mail_target(MACHINE);
    RexBindingRegistrar {
        services: services.clone(),
    }
    .bind(RexBindRequest {
        session: target.clone(),
        harness: RexInteractiveHarness::Codex,
        server: "unix:///private/rex.sock",
        block: "block:019f0000-0000-7000-8000-000000000001",
        peer_uid: 501,
        peer_pid: 41,
    })
    .await
    .unwrap();
    let config = RexFallbackConfig {
        enabled: true,
        ..Default::default()
    };
    let cooldown = Duration::from_secs(config.cooldown_secs);
    let (handle, worker) = RexFallbackNudgeWorker::new(services, config);
    let notices = CompositeApprovalNoticeDeliveryPort {
        book: Default::default(),
        machine: Some(MACHINE.parse().unwrap()),
        managed: None,
        lookup: Arc::new(|_| {
            Box::pin(std::future::ready(Ok(Some(resolved(
                MACHINE,
                Some(StoredCredentialHarness::Codex),
            )))))
        }),
        claude: MockTerminal::answering(Answer::NotHere, Arc::new(Mutex::new(Vec::new())), 1),
        codex: Arc::new(|_, _, _| Box::pin(std::future::ready(Answer::NotHere))),
        fallback: Some(handle.clone()),
        clock: clock.clone(),
    };
    let (_store, supervisor) = supervisor_without_sessions().await;
    let no_terminal: TerminalCheck =
        Arc::new(|_, _| Box::pin(std::future::ready(TerminalPreLoadCheck::Absent)));
    let given_up_wakes = CompositeWakeBridge {
        supervisor,
        store: Weak::new(),
        ownership: Arc::new(Absent),
        book: notices.book.clone(),
        machine: notices.machine.clone(),
        lookup: notices.lookup.clone(),
        claude: notices.claude.clone(),
        claude_check: no_terminal,
        codex: notices.codex.clone(),
        fallback: notices.fallback.clone(),
        clock: clock.clone(),
    };
    let wakes = CompositeWakeDeliveryPort::new(
        target.machine_id,
        Arc::new(ScriptedProof::None),
        crate::composite_wake_delivery::tests::unrestricted_directory(),
        WakeDeliveryTiers {
            managed_acp: None,
            codex_app_server: Arc::new(Absent),
            claude_peer: Arc::new(Absent),
        },
    )
    .with_fallback(Some(handle));
    let session = || "01934a50-1000-7000-8000-000000000020".parse().unwrap();
    let request = |last: u8| {
        format!("01934a50-1000-7000-8000-0000000000{last}")
            .parse()
            .unwrap()
    };
    let stop = tokio_util::sync::CancellationToken::new();
    let mut worker = std::pin::pin!(worker.run(stop.clone()));

    // The first notice is being written into the pane.
    let first = notices
        .deliver_notice(session(), request(30))
        .now_or_never();
    assert_eq!(first, Some(Answer::NotHere));
    assert!((&mut worker).now_or_never().is_none(), "the worker stopped");
    let written = clock.monotonic_now().after(REX_WRITE);
    assert!(
        clock.has_not_due_check_now(written),
        "no write is under way"
    );

    let second = notices
        .deliver_notice(session(), request(31))
        .now_or_never();
    assert_eq!(second, Some(Answer::NotHere), "{AT_ONCE}");
    given_up_wakes
        .enqueue_fallback(session(), vec![request(32), request(33)])
        .now_or_never()
        .expect(AT_ONCE);
    let wake = wakes
        .deliver_wake(wake_request(MessageDelivery::Auto, false))
        .now_or_never()
        .expect(AT_ONCE);
    assert_eq!(wake.unwrap(), WakeHandoverOutcome::Deferred);
    assert!((&mut worker).now_or_never().is_none(), "the worker stopped");
    assert!(rex.state().sent.is_empty());

    // The first line stands, and one more names what came meanwhile.
    for wait in [REX_WRITE, cooldown, REX_WRITE] {
        clock.advance(wait).unwrap();
        assert!((&mut worker).now_or_never().is_none(), "the worker stopped");
    }
    let sent: Vec<_> = rex.state().sent.iter().map(|(_, kind)| *kind).collect();
    assert_eq!(sent, [RexNudgeKind::Approval, RexNudgeKind::Combined]);
    stop.cancel();
    worker.await;
}
