//! Compare an indexed pump with the full-history rule through loss, restart and a changed answer set.
#![expect(
    clippy::unwrap_used,
    reason = "Every fixture and frame must be usable."
)]

use crate::custody_journey::recipient_session;
use central_link_client::{CorrelatedReceiptResults, LinkLaneDisposition};
use central_link_protocol::{MAX_RECEIPTS, ReceiptKind, ReceiptResult};
use hegel::{TestCase, generators};
use router_clock::ClockInstant;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use switchboard_machine_core_store::inbox_fixture::{
    InboxSeed, copy_database, damage_state, delete_row, snapshot,
};
use switchboard_machine_core_store::{InboxDecision, InboxOfferExpiry, InboxStore, RecordDelivery};
use switchboard_message_custody::{
    custody_operator::CustodyOperatorEvent,
    receipt_delivery::{ReceiptDelivery, ReceiptFrameOutcome},
};
use workspace_model::central_mail::MessageRecord;

use super::{
    receipt_fixtures::{
        NOW, StoredRow, at, connection, direct, key, notice, open_inbox, seen, stored_row, wake,
        writing,
    },
    receipt_model::{assert_settled, full_read_frame},
};

fn refusal(kind: &str, state: &str, reason: &str) -> Value {
    json!({"kind":kind, "state":{"kind":state,"reason":reason,"receipt":{"kind":"owed"}}})
}

fn initial_refusal(n: usize, reason: &str) -> StoredRow {
    let mut row = stored_row(n, direct(), json!({"kind":"notRequired"}), false);
    row.message = None;
    let mut state: Value = serde_json::from_str(&row.state).unwrap();
    *state.get_mut("decision").unwrap() = json!({"kind":"refused","reason":reason});
    row.state = state.to_string();
    row
}

fn base_rows() -> Vec<StoredRow> {
    let mut rows = vec![
        initial_refusal(1, "unknownSession"),
        stored_row(2, direct(), seen("direct", "owed"), false),
        stored_row(3, direct(), seen("direct", "owed"), true),
        stored_row(4, direct(), seen("direct", "owed"), true),
        stored_row(5, direct(), seen("direct", "owed"), false),
        initial_refusal(6, "ambiguousSession"),
        stored_row(7, wake(), seen("wake", "owed"), false),
    ];
    for (body, handoff) in [
        (direct(), json!({"kind":"pending"})),
        (direct(), json!({"kind":"completed"})),
        (
            direct(),
            json!({"kind":"direct","state":{"kind":"waiting"}}),
        ),
        (direct(), writing("direct")),
        (
            direct(),
            json!({"kind":"direct","state":{"kind":"notKnown"}}),
        ),
        (
            direct(),
            json!({"kind":"direct","state":{"kind":"notSeen"}}),
        ),
        (direct(), refusal("direct", "noticeRefused", "cannotSteer")),
        (direct(), seen("direct", "recorded")),
        (wake(), json!({"kind":"pending"})),
        (wake(), json!({"kind":"wake","state":{"kind":"waiting"}})),
        (wake(), writing("wake")),
        (wake(), json!({"kind":"wake","state":{"kind":"notKnown"}})),
        (wake(), seen("wake", "recorded")),
        (wake(), refusal("wake", "refused", "unknownSession")),
        (wake(), refusal("wake", "refused", "ambiguousSession")),
        (wake(), refusal("wake", "refused", "cannotSteer")),
        (wake(), seen("wake", "owed")),
        (notice(), writing("boardNotice")),
        (
            notice(),
            json!({"kind":"boardNotice","state":{"kind":"notKnown"}}),
        ),
        (notice(), json!({"kind":"completed"})),
        (notice(), json!({"kind":"pending"})),
    ] {
        rows.push(stored_row(rows.len() + 1, body, handoff, true));
    }
    for kind in ["direct", "wake"] {
        let mut rejected = seen(kind, "owed");
        *rejected.pointer_mut("/state/receipt").unwrap() =
            json!({"kind":"rejected","reason":"noSuchMessage"});
        let body = if kind == "direct" { direct() } else { wake() };
        rows.push(stored_row(rows.len() + 1, body, rejected, true));
    }
    rows
}

fn damaged_rows() -> Vec<StoredRow> {
    let mut state = stored_row(31, direct(), seen("direct", "owed"), true);
    state.state = "{".to_owned();
    let mut text = stored_row(32, wake(), seen("wake", "owed"), true);
    text.message = Some("{".to_owned());
    let mut shape = stored_row(33, direct(), seen("direct", "owed"), true);
    shape.message = Some("{}".to_owned());
    let mut mismatch = stored_row(34, wake(), seen("wake", "owed"), true);
    mismatch.message = stored_row(90, wake(), seen("wake", "owed"), true).message;
    let mut time = stored_row(35, direct(), seen("direct", "owed"), true);
    time.updated = i64::MAX;
    let mut finished = stored_row(36, direct(), seen("direct", "recorded"), true);
    finished.message = Some("{}".to_owned());
    vec![state, text, shape, mismatch, time, finished]
}

fn draw_store(case: &TestCase) -> Vec<StoredRow> {
    let mut rows = base_rows();
    let extra = case.draw(generators::integers::<u8>().max_value(32));
    // Guarantee overflow even if all random finals belong to wakes.
    for n in 100..100 + MAX_RECEIPTS + usize::from(extra) {
        let (body, handoff) = match case.draw(generators::integers::<u8>().max_value(5)) {
            0 => (direct(), seen("direct", "owed")),
            1 => (direct(), refusal("direct", "noticeRefused", "cannotSteer")),
            2 => (wake(), refusal("wake", "refused", "unknownSession")),
            3 => (wake(), refusal("wake", "refused", "ambiguousSession")),
            4 => (wake(), refusal("wake", "refused", "cannotSteer")),
            _ => (wake(), seen("wake", "owed")),
        };
        rows.push(stored_row(n, body, handoff, true));
    }
    let pending = case.draw(generators::integers::<u8>().max_value(40));
    for n in 200..200 + usize::from(pending) {
        rows.push(stored_row(n, direct(), seen("direct", "owed"), false));
    }
    for (index, row) in rows.iter_mut().enumerate() {
        // Keep the mutations in the first frame. Vary tied arrival groups independently of id.
        if index >= 7 {
            row.created += case.draw(generators::integers::<i64>().min_value(0).max_value(6));
        }
        let generation = match index {
            0 => 1,
            1 => 2,
            2 => 0,
            _ => case.draw(generators::integers::<u64>().max_value(9)),
        };
        if generation > 0 {
            let mut state: Value = serde_json::from_str(&row.state).unwrap();
            state
                .as_object_mut()
                .unwrap()
                .insert("target_generation".to_owned(), json!(generation));
            row.state = state.to_string();
        }
    }
    rows.extend(damaged_rows());
    rows.reverse();
    rows
}

fn answer(n: u8) -> ReceiptResult {
    match n % 4 {
        0 => ReceiptResult::Recorded,
        1 => ReceiptResult::AlreadySettled,
        2 => ReceiptResult::NoSuchMessage,
        _ => ReceiptResult::NotApplicable,
    }
}

#[test]
fn indexed_receipts_agree_with_full_history() {
    let mut nonempty = 0_usize;
    hegel::Hegel::new(|case: TestCase| {
        nonempty += usize::from(check_history(case));
    })
    .settings(hegel::Settings::new().test_cases(8))
    .run();
    eprintln!("nonempty frames after attachment upgrade={nonempty}");
    assert!(
        nonempty > 0,
        "no new receipt frame after any attachment upgrade"
    );
}

fn check_history(case: TestCase) -> bool {
    let rows = draw_store(&case);
    let rotation = case.draw(generators::integers::<u8>().max_value(3));
    let answers: Vec<_> = (0..MAX_RECEIPTS)
        .map(|_| answer(case.draw(generators::integers::<u8>().max_value(3))))
        .collect();
    let losses = case.draw(generators::integers::<u8>().min_value(1).max_value(3));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(Box::pin(compare_history(rows, answers, rotation, losses)))
}

async fn change_in_flight(store: &mut InboxStore) {
    for id in [1, 2] {
        let message =
            MessageRecord::queued_central(key(id), recipient_session(), direct(), at(NOW));
        let upgraded = store
            .record_delivery_with_generation(
                &message,
                InboxDecision::Accepted,
                NOW - 1,
                InboxOfferExpiry::DirectWithExpiry(at(NOW + 60_000)),
                Some(10),
            )
            .await
            .unwrap();
        assert_eq!(
            upgraded,
            RecordDelivery::Upgraded {
                decision: InboxDecision::Accepted
            }
        );
    }
    let damaged = damage_state(store, key(3).as_str()).await.unwrap();
    let missing = delete_row(store, key(4).as_str()).await.unwrap();
    assert_eq!((damaged, missing), (1, 1));
}

fn faults(events: &[CustodyOperatorEvent]) -> Vec<String> {
    let mut keys = events
        .iter()
        .filter_map(|event| match event {
            CustodyOperatorEvent::CorruptInboxRow(row) => Some(row.key.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    keys.sort();
    keys
}

async fn compare_history(
    rows: Vec<StoredRow>,
    mut answers: Vec<ReceiptResult>,
    rotation: u8,
    losses: u8,
) -> bool {
    let root = tempfile::tempdir().unwrap();
    let mut source = open_inbox(&root.path().join("reference.sqlite")).await;
    let file = root.path().join("indexed.sqlite");
    let mut tx = InboxSeed::begin(&mut source).await.unwrap();
    for row in &rows {
        tx.insert(row).await.unwrap();
    }
    tx.commit().await.unwrap();
    copy_database(&mut source, file.to_str().unwrap())
        .await
        .unwrap();
    let original = snapshot(&mut source).await.unwrap();
    let expected = full_read_frame(&mut source).await;
    assert_eq!(expected.len(), MAX_RECEIPTS);
    for id in 1..=7 {
        assert!(expected.iter().any(|r| r.message_id == key(id)));
    }
    assert_eq!(
        expected.iter().filter(|r| r.message_id == key(5)).count(),
        2
    );
    assert_eq!(
        expected.iter().filter(|r| r.message_id == key(7)).count(),
        1
    );

    let attempt = connection();
    let mut store = open_inbox(&file).await;
    let mut events = Vec::new();
    let mut pump = ReceiptDelivery::default();
    let initial = pump
        .prepare_frame(&mut store, &mut events, &attempt, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        initial.command(ClockInstant::ZERO).receipts.receipts(),
        expected
    );
    assert_eq!(
        faults(&events),
        (31..=35).map(|n| key(n).to_string()).collect::<Vec<_>>()
    );
    drop(store);

    // Lose volatile flight state and rebuild the frame from the reopened file.
    let mut store = open_inbox(&file).await;
    let mut pump = ReceiptDelivery::default();
    let mut frame = pump
        .prepare_frame(&mut store, &mut events, &attempt, NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        frame.command(ClockInstant::ZERO).receipts.receipts(),
        expected
    );
    for _ in 0..losses {
        let outcome = pump
            .settle_frame(
                &mut store,
                &mut events,
                frame,
                Some(&attempt),
                LinkLaneDisposition::AnswerLost,
                NOW,
            )
            .await
            .unwrap();
        assert_eq!(outcome, ReceiptFrameOutcome::RetryPending);
        frame = pump
            .prepare_frame(&mut store, &mut events, &attempt, NOW)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            frame.command(ClockInstant::ZERO).receipts.receipts(),
            expected
        );
    }
    assert_eq!(snapshot(&mut store).await.unwrap(), original);
    change_in_flight(&mut store).await;
    let before = snapshot(&mut store).await.unwrap();
    // Walk all four answers on surviving finals, in a drawn rotation. Other
    // answer positions are drawn independently, including the superseded ones.
    let mut walked = 0;
    for (sent, result) in expected.iter().zip(&mut answers) {
        if walked < 4
            && !matches!(sent.kind, ReceiptKind::Delivered { .. })
            && ![1, 2, 3, 4, 6]
                .into_iter()
                .any(|n| sent.message_id == key(n))
        {
            *result = answer(rotation + walked);
            walked += 1;
        }
    }
    assert_eq!(walked, 4);
    events.clear();
    let reply = CorrelatedReceiptResults {
        correlation_id: frame.command(ClockInstant::ZERO).correlation_id,
        results: answers.clone(),
    };
    let outcome = pump
        .settle_frame(
            &mut store,
            &mut events,
            frame,
            Some(&attempt),
            LinkLaneDisposition::Answered {
                reply,
                accepted_at: ClockInstant::ZERO,
            },
            NOW,
        )
        .await
        .unwrap();
    assert_eq!(
        outcome,
        ReceiptFrameOutcome::Confirmed {
            results: answers.clone()
        }
    );
    assert_eq!(faults(&events), [key(3).to_string()]);
    drop(store);
    let mut reopened = open_inbox(&file).await;
    let after = snapshot(&mut reopened).await.unwrap();
    let settled = assert_settled(&before, &after, &expected, &answers);
    report_reach(&original, &settled, losses);

    let next = full_read_frame(&mut reopened).await;
    let prepared = ReceiptDelivery::default()
        .prepare_frame(&mut reopened, &mut events, &attempt, NOW)
        .await
        .unwrap()
        .map(|frame| frame.command(ClockInstant::ZERO));
    let actual = prepared
        .as_ref()
        .map(|command| command.receipts.receipts())
        .unwrap_or_default();
    assert_eq!(actual, next, "frame after the newer attachment");
    for id in [key(1), key(2)] {
        assert!(
            actual.iter().any(|receipt| receipt.message_id == id
                && receipt.target_generation.map(|generation| generation.get()) == Some(10)),
            "missing generation 10 for {id}"
        );
    }
    !actual.is_empty()
}

fn report_reach(rows: &[StoredRow], settled: &[ReceiptResult], losses: u8) {
    let mut states = BTreeMap::<String, usize>::new();
    for row in rows {
        if let Ok(state) = serde_json::from_str::<Value>(&row.state) {
            let kind = state.pointer("/handoff/kind").unwrap().as_str().unwrap();
            let step = state
                .pointer("/handoff/state/kind")
                .and_then(Value::as_str)
                .unwrap_or("");
            *states.entry(format!("{kind}/{step}")).or_default() += 1;
        }
    }
    for name in [
        "pending/",
        "completed/",
        "notRequired/",
        "direct/waiting",
        "direct/writing",
        "direct/notKnown",
        "direct/notSeen",
        "direct/seen",
        "direct/noticeRefused",
        "wake/waiting",
        "wake/writing",
        "wake/notKnown",
        "wake/seen",
        "wake/refused",
        "boardNotice/writing",
        "boardNotice/notKnown",
    ] {
        assert!(states.contains_key(name), "{name}: {states:?}");
    }
    eprintln!(
        "stored variants={states:?}, restart=1 retries={losses} upgrades=2 damaged=5 newly damaged=1 missing=1"
    );
    for n in 0..4 {
        let kind = answer(n);
        let count = settled.iter().filter(|result| **result == kind).count();
        eprintln!("settled {kind:?}={count}");
        assert!(count > 0, "{kind:?}");
    }
}
