use super::*;
use hegel::generators as gs;

#[path = "session_binding_runtime_test.rs"]
mod runtime;

const MACHINE: &str = "019f0000-0000-7000-8000-00000000c001";
const ORG: &str = "019f0000-0000-7000-8000-00000000c002";
fn hub() -> SessionBindingHub {
    SessionBindingHub {
        epoch: ORG.parse().unwrap(),
        machine: MACHINE.parse().unwrap(),
        organization: ORG.into(),
        clock: Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        state: Mutex::new(FeedState::new()),
        published: tokio::sync::Notify::new(),
        builds: Default::default(),
        refreshes: Default::default(),
    }
}
fn row(n: usize, generation: u64) -> RegisteredWorkspace {
    RegisteredWorkspace {
        service_id: "service".into(),
        endpoint_id: "endpoint".into(),
        session_id: n.to_string(),
        workspace_id: ORG.parse().unwrap(),
        attachment_generation: generation,
    }
}
#[test]
fn hegel_snapshot_and_live_replacements_are_one_history() {
    const SEED: u64 = 0x51b1_0257;
    let mut reach = [0; 7];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let hub = hub();
        // Exercise both sides of the 256-row chunk boundary in generated histories.
        let minimum = if case.draw(gs::booleans()) { 257 } else { 0 };
        let count = case.draw(gs::integers::<u16>().min_value(minimum).max_value(300));
        let rows = (0..count).map(|n| row(usize::from(n) + 1, 1)).collect();
        hub.publish(table(rows));
        let mut feed = hub.subscribe(MACHINE.parse().unwrap()).unwrap();
        let mut revision = 1;
        let mut generation = 0;
        let mut held = None;
        for _ in 0..10 {
            let next = case.draw(gs::integers::<u8>().max_value(3));
            let mut rows = (0..count)
                .map(|n| row(usize::from(n) + 1, 1))
                .collect::<Vec<_>>();
            if next > 0 {
                rows.push(row(0, u64::from(next)))
            }
            hub.publish(table(rows));
            if next == generation {
                assert!(matches!(
                    feed.changes.try_recv(),
                    Err(broadcast::error::TryRecvError::Empty)
                ));
                reach[3] += 1;
            } else {
                revision += 1;
                let Event::BindingChanged {
                    revision: seen,
                    binding,
                    broker_epoch,
                } = feed.changes.try_recv().unwrap()
                else {
                    panic!()
                };
                assert_eq!((seen, broker_epoch), (revision, hub.epoch));
                assert_eq!(binding.session_id, "0");
                assert_eq!(binding.workspace_id.is_some(), next > 0);
                if next == 0 {
                    assert_eq!(held.take(), Some(binding.attachment_generation));
                    reach[2] += 1;
                } else {
                    assert_eq!(binding.attachment_generation, u64::from(next));
                    held = Some(u64::from(next));
                    reach[usize::from(generation > 0)] += 1;
                }
            }
            generation = next;
        }
        let mut total = 0;
        for (index, event) in feed.snapshot.iter().enumerate() {
            let Event::SnapshotChunk {
                revision,
                chunk_index,
                last,
                bindings,
                ..
            } = event
            else {
                panic!()
            };
            assert_eq!(
                (*revision, *chunk_index as usize, *last),
                (1, index, index + 1 == feed.snapshot.len())
            );
            assert!(bindings.len() <= 256);
            total += bindings.len();
        }
        assert_eq!(total, usize::from(count));
        if count > 256 {
            assert!(feed.snapshot.len() > 1);
            reach[4] += 1;
        }
        // Keep a subscriber idle across the generated terminal phase. Both a
        // missed revision and an unrepresentable table require a fresh snapshot.
        if case.draw(gs::booleans()) {
            let extra = case.draw(gs::integers::<u8>().max_value(8));
            for step in 0..QUEUE + 2 + usize::from(extra) {
                hub.publish(table(vec![row(0, u64::try_from(step).unwrap() + 1)]));
            }
            assert!(matches!(
                feed.changes.try_recv(),
                Err(broadcast::error::TryRecvError::Lagged(_))
            ));
            reach[5] += 1;
        } else {
            let extra = case.draw(gs::integers::<u8>().max_value(8));
            hub.publish(table(
                (0..=MAX_ROWS + usize::from(extra))
                    .map(|n| row(n, 1))
                    .collect(),
            ));
            assert!(feed.fence.is_cancelled());
            assert!(matches!(
                hub.subscribe(MACHINE.parse().unwrap()),
                Err(FeedRefusal::Unavailable)
            ));
            reach[6] += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(100).seed(Some(SEED)))
    .run();
    eprintln!(
        "binding seed {SEED:#x} add, replace, withdraw, unchanged, split, lag, overflow {reach:?}"
    );
    assert!(reach.iter().all(|n| *n > 0));
}
#[tokio::test]
async fn oversized_snapshots_and_lag_are_fenced() {
    let hub = hub();
    let machine = MACHINE.parse().unwrap();
    let long = (0..90)
        .map(|n| RegisteredWorkspace {
            session_id: format!("{n}{}", "x".repeat(4000)),
            ..row(n, 1)
        })
        .collect();
    hub.publish(table(long));
    let mut feed = hub.subscribe(machine).unwrap();
    assert!(feed.snapshot.len() > 1);
    assert!(
        feed.snapshot
            .iter()
            .all(|frame| serde_json::to_vec(frame).unwrap().len() <= 200_000)
    );
    for n in 1..=QUEUE + 1 {
        hub.publish(table(vec![row(0, n as u64)]));
    }
    assert_eq!(feed.next().await, Err(FeedRefusal::Unavailable));
    let active = hub.subscribe(machine).unwrap();
    hub.publish(table((0..=MAX_ROWS).map(|n| row(n, 1)).collect()));
    assert!(active.fence.is_cancelled());
    assert!(matches!(
        hub.subscribe(machine),
        Err(FeedRefusal::Unavailable)
    ));
}

#[test]
fn poisoned_feed_lock_reports_a_distinct_parking_reason() {
    let hub = hub();
    std::thread::scope(|scope| {
        let poison = scope.spawn(|| {
            let _guard = hub.state.lock().unwrap();
            panic!("poison the feed lock");
        });
        assert!(poison.join().is_err());
    });
    assert_eq!(
        hub.publish(Some(Table::new())),
        PublishOutcome::LockPoisoned
    );
    assert!(matches!(
        hub.subscribe(MACHINE.parse().unwrap()),
        Err(FeedRefusal::Unavailable)
    ));
}

#[tokio::test]
async fn overflow_mid_publication_fences_the_incomplete_delta_batch() {
    let hub = hub();
    let machine = MACHINE.parse().unwrap();
    assert_eq!(
        hub.publish(table(vec![row(1, 1), row(2, 1)])),
        PublishOutcome::Continue
    );
    hub.state.lock().unwrap().revision = u64::MAX - 1;
    let mut feed = hub.subscribe(machine).unwrap();
    assert_eq!(
        hub.publish(table(vec![row(1, 2), row(2, 2)])),
        PublishOutcome::RevisionExhausted
    );
    assert!(feed.fence.is_cancelled());
    assert_eq!(feed.next().await, Err(FeedRefusal::Unavailable));
    assert_eq!(
        hub.publish(table(vec![row(1, 3)])),
        PublishOutcome::RevisionExhausted
    );
    assert!(matches!(
        hub.subscribe(machine),
        Err(FeedRefusal::Unavailable)
    ));
    assert_eq!(hub.state.lock().unwrap().revision, u64::MAX);
}
