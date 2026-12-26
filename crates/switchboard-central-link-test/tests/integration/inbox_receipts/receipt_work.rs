//! SQLite work at fixed open work, and recovery through both startup runners.
#![expect(
    clippy::unwrap_used,
    reason = "Every fixture, query and frame must succeed."
)]

use central_link_client::{CorrelatedReceiptResults, LinkLaneDisposition};
use central_link_protocol::ReceiptResult;
use router_clock::{ClockInstant, ManualClock};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_central_link::link_lane::link_lane_channel;
use switchboard_machine_core_store::{
    DirectHandoff, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalOutbox, MachineLocalStore,
    WakeHandoff,
    inbox_fixture::{InboxSeed, count_steps},
};
use switchboard_message_custody::{
    custody_link::CustodyLink,
    custody_task::custody_task,
    flush_clock::MachineFlushJitter,
    handover_notice::{ManagedNoticePort, ManagedNoticeRun, NoticeDeferred, NoticeFuture},
    outbox_work::OutboxWork,
    receipt_delivery::{ReceiptDelivery, ReceiptFrameOutcome},
    recipient_inbox::RecipientInbox,
    wake_handover::{
        WakeDeliveryFuture, WakeDeliveryPort, WakeDeliveryRequest, WakeHandoverUncertain,
    },
};
use switchboard_message_system::test_support::RecordCustody;
use tokio::sync::mpsc;
use workspace_ids::SessionRef;

use super::receipt_fixtures::{
    NOW, at, connection, direct, key, notice, open_inbox, seen, seen_at, stored_row, stored_row_at,
    wake, writing,
};
use crate::custody_journey::{KnownDeliverySession, recipient_session};

pub(crate) async fn seed_history(
    tx: &mut InboxSeed<'_>,
    history: u32,
    target: &SessionRef,
    now: i64,
) {
    // Round cumulative shares, assigning the small remainder to notKnown.
    let mut start = 0;
    for (share, body, handoff) in [
        (
            3300,
            direct(),
            json!({"kind":"direct","state":{"kind":"notSeen"}}),
        ),
        (6580, notice(), json!({"kind":"completed"})),
        (8910, direct(), seen_at("direct", "recorded", now)),
        (9720, notice(), json!({"kind":"pending"})),
        (9970, wake(), seen_at("wake", "recorded", now)),
        (
            10000,
            direct(),
            json!({"kind":"direct","state":{"kind":"notKnown"}}),
        ),
    ] {
        let end = history * share / 10_000;
        let recipient =
            if handoff.get("kind").and_then(serde_json::Value::as_str) == Some("pending") {
                recipient_session()
            } else {
                target.clone()
            };
        tx.repeat(
            &stored_row_at(1, body, handoff, true, recipient, now),
            start + 1,
            end - start,
        )
        .await
        .unwrap();
        start = end;
    }
}

async fn seed_work(store: &mut InboxStore, history: u32) {
    let mut tx = InboxSeed::begin(store).await.unwrap();
    seed_history(&mut tx, history, &recipient_session(), NOW).await;
    for (n, body, handoff) in [
        (11001, direct(), seen("direct", "owed")),
        (11002, wake(), seen("wake", "owed")),
        (11003, direct(), seen("direct", "owed")),
        (11004, wake(), seen("wake", "owed")),
        (11005, direct(), writing("direct")),
        (11006, wake(), writing("wake")),
    ] {
        tx.insert(&stored_row(n, body, handoff, n < 11005))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

#[derive(Clone, Copy)]
enum Call {
    Prepare,
    Settle,
    Wakes,
    Recovery,
}

async fn measure(store: &mut InboxStore, call: Call) -> (usize, usize) {
    let mut pump = ReceiptDelivery::default();
    let attempt = connection();
    let mut events = vec![];
    let frame = if matches!(call, Call::Settle) {
        pump.prepare_frame(store, &mut events, &attempt, NOW)
            .await
            .unwrap()
    } else {
        None
    };
    let measured = Box::pin(count_steps(store, async |store| match call {
        Call::Prepare => {
            let frame = pump
                .prepare_frame(store, &mut events, &attempt, NOW)
                .await
                .unwrap()
                .unwrap();
            let sent = frame.command(ClockInstant::ZERO);
            let ids: Vec<_> = sent
                .receipts
                .receipts()
                .iter()
                .map(|r| r.message_id.clone())
                .collect();
            assert_eq!(ids, [11005, 11006, 11001, 11003, 11002, 11004].map(key));
            ids.len()
        }
        Call::Settle => {
            let frame = frame.unwrap();
            let sent = frame.command(ClockInstant::ZERO);
            let results = vec![ReceiptResult::Recorded; 6];
            let answer = LinkLaneDisposition::Answered {
                reply: CorrelatedReceiptResults {
                    correlation_id: sent.correlation_id,
                    results: results.clone(),
                },
                accepted_at: ClockInstant::ZERO,
            };
            let outcome = pump
                .settle_frame(store, &mut events, frame, Some(&attempt), answer, NOW)
                .await
                .unwrap();
            assert_eq!(outcome, ReceiptFrameOutcome::Confirmed { results });
            sent.receipts.receipts().len()
        }
        Call::Wakes => {
            let scan = store.scan_unfinished_wake_handoffs().await.unwrap();
            assert!(scan.corrupt_rows.is_empty());
            assert_eq!(scan.healthy.first().unwrap().message_id, key(11006));
            scan.healthy.len()
        }
        Call::Recovery => {
            let scan = store.scan_writing_direct_handoffs().await.unwrap();
            assert!(scan.corrupt_rows.is_empty());
            assert_eq!(scan.healthy.first().unwrap().message_id, key(11005));
            scan.healthy.len()
        }
    }))
    .await
    .unwrap();
    assert!(events.is_empty(), "{events:?}");
    if matches!(call, Call::Settle) {
        assert!(store.pending_receipts().await.unwrap().healthy.is_empty());
        assert!(
            store
                .owed_handoff_receipts()
                .await
                .unwrap()
                .healthy
                .is_empty()
        );
    }
    measured
}

#[tokio::test]
async fn fixed_work_does_not_load_retained_history() {
    // Settle runs last because it changes the six open rows.
    let wake_walk = Some("the wake index includes finished wakes");
    let startup_walk = Some("one table walk per start for writing and damage");
    let cases = [
        ("prepare_frame", 6, Call::Prepare, None),
        ("wake read", 1, Call::Wakes, wake_walk),
        ("startup", 1, Call::Recovery, startup_walk),
        ("settle_frame", 6, Call::Settle, None),
    ];
    let mut baseline = std::collections::BTreeMap::new();
    for history in [100, 5_000, 10_000] {
        let root = tempfile::tempdir().unwrap();
        let mut store = open_inbox(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
        seed_work(&mut store, history).await;
        for (name, open, call, may_grow) in cases {
            let (rows, steps) = Box::pin(measure(&mut store, call)).await;
            eprintln!(
                "{name}: history={history}, returned={rows}, steps={steps}, may grow={may_grow:?}"
            );
            assert_eq!(rows, open, "{name}");
            assert!(steps > 0, "{name}");
            let small = *baseline.entry(name).or_insert(steps);
            if may_grow.is_none() {
                // SQLite descends a deeper B-tree inside the same seek opcode.
                // Extra page reads therefore earn zero extra VM instructions.
                assert!(steps <= small, "{name}: {steps} > {small}");
            }
        }
    }
}

// Recovery must not even probe the managed writer for an interrupted claim.
#[derive(Default)]
struct NoNoticeOffers(AtomicUsize);

impl NoNoticeOffers {
    fn ready_calls(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

impl ManagedNoticePort for NoNoticeOffers {
    fn ready<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(Err(NoticeDeferred::WaitingForSession)))
    }
}

struct NoWakeOffers;

impl WakeDeliveryPort for NoWakeOffers {
    fn deliver_wake(&self, _: WakeDeliveryRequest) -> WakeDeliveryFuture<'_> {
        Box::pin(std::future::ready(Err(WakeHandoverUncertain)))
    }
}

#[tokio::test]
async fn startup_settles_both_interrupted_writes_among_a_thousand_finished_rows() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = open_inbox(&file).await;
    let mut seed = InboxSeed::begin(&mut store).await.unwrap();
    seed.repeat(
        &stored_row(1, direct(), seen("direct", "recorded"), true),
        1,
        750,
    )
    .await
    .unwrap();
    seed.repeat(
        &stored_row(1, wake(), seen("wake", "recorded"), true),
        751,
        250,
    )
    .await
    .unwrap();
    seed.insert(&stored_row(1001, direct(), writing("direct"), true))
        .await
        .unwrap();
    seed.insert(&stored_row(1002, wake(), writing("wake"), true))
        .await
        .unwrap();
    let mut broken = stored_row(1003, direct(), seen("direct", "recorded"), true);
    broken.message = Some("{".to_owned());
    seed.insert(&broken).await.unwrap();
    seed.commit().await.unwrap();
    drop(store);

    let clock = Arc::new(ManualClock::new(at(NOW - 20_000)));
    let session = recipient_session();
    let (lane, _owner) = link_lane_channel();
    let outbox = MachineLocalOutbox::new(MachineLocalStore::open(&file).await.unwrap());
    let custody = CustodyLink::new(
        Arc::new(lane),
        clock.clone(),
        Arc::new(MachineFlushJitter::new(&session.machine_id)),
        OutboxWork::new(Box::new(outbox), clock.clone()),
        RecipientInbox::new(
            open_inbox(&file).await,
            session.machine_id,
            Arc::new(KnownDeliverySession {
                session_id: session.session_id,
            }),
            clock,
        ),
    );
    let port = Arc::new(NoNoticeOffers::default());
    let (sink, mut events) = mpsc::unbounded_channel();
    let (_calls, group) = custody_task(
        custody
            .with_notice_port(port.clone())
            .with_wake_delivery_port(Arc::new(NoWakeOffers)),
        Arc::new(RecordCustody(sink)),
    );
    // Both runners recover before their first stop check. Join is the barrier.
    group.request_stop();
    group.join().await.unwrap();
    assert_eq!(port.ready_calls(), 0);
    while let Ok(event) = events.try_recv() {
        assert!(
            !matches!(
                event,
                switchboard_message_custody::custody_task::CustodyTaskEvent::Failed(_)
            ),
            "{event:?}"
        );
    }

    let mut reopened = open_inbox(&file).await;
    let recovery = reopened.scan_writing_direct_handoffs().await.unwrap();
    assert!(recovery.healthy.is_empty());
    assert_eq!(recovery.corrupt_rows.len(), 1);
    let fault = recovery.corrupt_rows.first().unwrap();
    assert_eq!((&fault.key, fault.field), (&broken.id, "message_json"));
    let direct = reopened.scan_direct_handoffs().await.unwrap();
    assert_eq!(
        direct
            .healthy
            .iter()
            .find(|row| row.message_id == key(1001))
            .unwrap()
            .handoff,
        DirectHandoff::NotKnown
    );
    let wakes = reopened.scan_wake_handoffs().await.unwrap();
    assert_eq!(
        wakes
            .healthy
            .iter()
            .find(|row| row.message_id == key(1002))
            .unwrap()
            .handoff,
        WakeHandoff::NotKnown {
            receipt: switchboard_machine_core_store::HandoffReceiptState::Owed,
        }
    );
}
