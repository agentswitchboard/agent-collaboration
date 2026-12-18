use super::*;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use hegel::generators as gs;
use router_clock::ManualClock;
use std::sync::atomic::{AtomicU64, Ordering};

const MACHINE: &str = "019f0000-0000-7000-8000-00000000c001";
const ORG: &str = "019f0000-0000-7000-8000-00000000c002";
struct Counter(Arc<AtomicU64>);
impl DaemonPeerGenerationPort for Counter {
    fn allocate_next_generation<'a>(
        &'a mut self,
        _: &'a MachineId,
        _: i64,
    ) -> Pin<Box<dyn Future<Output = Result<u64, GenerationError>> + Send + 'a>> {
        Box::pin(async { Ok(self.0.fetch_add(1, Ordering::SeqCst) + 1) })
    }
}
fn registry(clock: &Arc<ManualClock>, counter: &Arc<AtomicU64>) -> Arc<DaemonPeerRegistry> {
    Arc::new(
        DaemonPeerRegistry::new(
            MACHINE.parse().unwrap(),
            ORG.parse().unwrap(),
            clock.clone(),
            Box::new(Counter(counter.clone())),
        )
        .unwrap(),
    )
}

fn proof(registry: &DaemonPeerRegistry, mutation: u8) -> (Challenge, String) {
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[5; 32]).unwrap();
    let machine = MACHINE.parse().unwrap();
    let deadline = registry.clock.monotonic_now().after(Duration::from_secs(5));
    let challenge = registry
        .challenge(
            machine,
            "127.0.0.1:4000".parse().unwrap(),
            &STANDARD.encode(key.public_key().as_ref()),
            deadline,
        )
        .unwrap();
    let mut message =
        peer_pop::transcript(machine, challenge.addr, &challenge.nonce, &challenge.key);
    let mut signature = [0; 3309];
    match mutation {
        1 => message[31] ^= 1,
        2 => message[47] ^= 1,
        3 => message[64] ^= 1,
        4 => *message.last_mut().unwrap() ^= 1,
        _ => (),
    }
    key.sign(&message, &mut signature).unwrap();
    if mutation == 5 {
        signature[0] ^= 1;
    }
    (challenge, STANDARD.encode(signature))
}

#[test]
fn hegel_rejected_or_expired_proofs_do_not_reserve_generations() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut reach = [0usize; 7];
    hegel::Hegel::new(|tc: hegel::TestCase| {
        let mutation = tc.draw(gs::integers::<u8>().max_value(5));
        let elapsed = match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => 4999,
            1 => 5000,
            _ => tc.draw(gs::integers::<u64>().max_value(10000)),
        };
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let count = Arc::new(AtomicU64::new(0));
        let broker = registry(&clock, &count);
        let (challenge, sig) = proof(&broker, mutation);
        clock.advance(Duration::from_millis(elapsed)).unwrap();
        let result = runtime.block_on(broker.register(challenge, &sig));
        let valid = mutation == 0 && elapsed < 5000;
        assert_eq!(result.is_ok(), valid);
        assert_eq!(count.load(Ordering::SeqCst), u64::from(valid));
        assert_eq!(broker.directory().active.is_some(), valid);
        reach[if elapsed >= 5000 {
            6
        } else {
            usize::from(mutation)
        }] += 1;
    })
    .settings(hegel::Settings::new().test_cases(200))
    .run();
    eprintln!("proof valid, machine, address, nonce, key, signature, expired: {reach:?}");
    assert!(reach.iter().all(|n| *n > 0));
}

#[test]
fn hegel_lease_history_preserves_the_generation_floor_across_restarts() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let mut reach = [0usize; 6];
    hegel::Hegel::new(|tc| lease_history(&runtime, tc, &mut reach))
        .settings(hegel::Settings::new().test_cases(128))
        .run();
    eprintln!("lease register, replace, renew, expire, withdraw, restart: {reach:?}");
    assert!(reach.iter().all(|n| *n > 0));
}

fn lease_history(runtime: &tokio::runtime::Runtime, tc: hegel::TestCase, reach: &mut [usize; 6]) {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let counter = Arc::new(AtomicU64::new(tc.draw(gs::integers::<u32>()).into()));
    let mut expected = counter.load(Ordering::SeqCst);
    let mut broker = registry(&clock, &counter);
    let machine = MACHINE.parse().unwrap();
    let mut feed = broker.subscribe(machine).unwrap();
    let mut cursor = 1;
    let mut lease: Option<Registration> = None;
    let mut expiry = 0;
    let mut key = Uuid::nil();
    for _ in 0..tc.draw(gs::integers::<u8>().min_value(3).max_value(12)) {
        let action = tc.draw(gs::integers::<u8>().max_value(5));
        if action == 5 {
            let old = broker.epoch;
            drop(lease.take());
            broker = registry(&clock, &counter);
            feed = broker.subscribe(machine).unwrap();
            assert_ne!(broker.epoch, old);
            assert!(
                matches!(&feed.snapshot,Event::Snapshot{cursor:1,entries,..} if entries.is_empty())
            );
            cursor = 1;
            reach[5] += 1;
            continue;
        }
        cursor += 1;
        if action == 0 || lease.is_none() {
            let (challenge, sig) = proof(&broker, 0);
            let fresh = runtime.block_on(broker.register(challenge, &sig)).unwrap();
            expected += 1;
            let replaced = lease.replace(fresh);
            if let Some(mut old) = replaced {
                assert!(old.renew().is_err());
                drop(old);
                assert!(broker.directory().active.is_some());
                reach[1] += 1;
            }
            let event = runtime.block_on(feed.next()).unwrap();
            let Event::PeerIdentityChanged {
                entry,
                cursor: c,
                broker_epoch,
            } = event
            else {
                panic!()
            };
            assert_eq!(
                (c, broker_epoch, entry.serving_generation),
                (cursor, broker.epoch, expected)
            );
            key = entry.identity_key_id;
            expiry = entry.not_after_unix_ms;
            assert_eq!(expiry, millis(&*clock).unwrap() + 300000);
            reach[0] += 1;
        } else if action == 1 || action == 2 {
            clock.advance(Duration::from_secs(150)).unwrap();
            lease.as_mut().unwrap().renew().unwrap();
            expiry += 150000;
            assert_eq!(
                runtime.block_on(feed.next()).unwrap(),
                Event::PeerLeaseRenewed {
                    broker_epoch: broker.epoch,
                    cursor,
                    machine_id: machine,
                    serving_generation: expected,
                    identity_key_id: key,
                    not_after_unix_ms: expiry,
                }
            );
            reach[2] += 1;
        } else {
            if action == 3 {
                clock.advance(Duration::from_secs(300)).unwrap();
                assert!(lease.as_mut().unwrap().renew().is_err());
            }
            drop(lease.take());
            assert_eq!(
                runtime.block_on(feed.next()).unwrap(),
                Event::PeerWithdrawn {
                    broker_epoch: broker.epoch,
                    cursor,
                    machine_id: machine
                }
            );
            reach[usize::from(action)] += 1;
        }
        assert_eq!(counter.load(Ordering::SeqCst), expected);
        let snapshot = broker.subscribe(machine).unwrap().snapshot;
        let Event::Snapshot {
            entries, cursor: 1, ..
        } = snapshot
        else {
            panic!()
        };
        assert_eq!(
            entries
                .first()
                .map(|r| (r.identity_key_id, r.serving_generation, r.not_after_unix_ms)),
            lease.as_ref().map(|_| (key, expected, expiry))
        );
    }
}

#[test]
fn invalid_openings_receive_no_challenge() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let broker = registry(&clock, &Arc::new(AtomicU64::new(0)));
    for (id, addr, len) in [
        (ORG, "127.0.0.1:1", 1952),
        (MACHINE, "127.0.0.1:0", 1952),
        (MACHINE, "192.0.2.1:1", 1952),
        (MACHINE, "[::1]:1", 1951),
        (MACHINE, "127.0.0.1:1", 1953),
    ] {
        assert!(
            broker
                .challenge(
                    id.parse().unwrap(),
                    addr.parse().unwrap(),
                    &STANDARD.encode(vec![0; len]),
                    ClockInstant::ZERO.after(Duration::from_secs(5))
                )
                .is_err()
        );
    }
}

struct ReservationBarrier {
    entered: Option<tokio::sync::oneshot::Sender<()>>,
    resume: tokio::sync::Notify,
}

impl DaemonPeerGenerationPort for ReservationBarrier {
    fn allocate_next_generation<'a>(
        &'a mut self,
        _: &'a MachineId,
        _: i64,
    ) -> Pin<Box<dyn Future<Output = Result<u64, GenerationError>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(entered) = self.entered.take() {
                entered.send(()).unwrap();
                self.resume.notified().await;
            }
            Err(GenerationError::Exhausted)
        })
    }
}

#[tokio::test]
async fn cancelled_or_refused_reservations_publish_nothing() {
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let port = ReservationBarrier {
        entered: Some(entered),
        resume: tokio::sync::Notify::new(),
    };
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let broker = Arc::new(
        DaemonPeerRegistry::new(
            MACHINE.parse().unwrap(),
            ORG.parse().unwrap(),
            clock,
            Box::new(port),
        )
        .unwrap(),
    );
    let mut feed = broker.subscribe(MACHINE.parse().unwrap()).unwrap();
    let (challenge, signature) = proof(&broker, 0);
    {
        let registration = broker.register(challenge, &signature);
        tokio::select! {
            result=waiting=>result.unwrap(),
            _=registration=>panic!("published before the allocation completed"),
        }
    }
    let (challenge, signature) = proof(&broker, 0);
    assert!(matches!(
        broker.register(challenge, &signature).await,
        Err(FeedRefusal::Unavailable)
    ));
    assert!(matches!(
        feed.events.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    assert!(broker.directory().active.is_none());
}
