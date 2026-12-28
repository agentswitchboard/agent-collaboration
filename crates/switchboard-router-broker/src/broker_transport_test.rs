use super::*;
use router_clock::ManualClock;

#[test]
fn buckets_refill_on_the_injected_clock_without_banking_idle_time() {
    for (limits, burst, interval) in [
        (SocketKind::Mint.limits(), 8, 500),
        (SocketKind::Broker.limits(), 16, 250),
        (Limits::DAEMON, 32, 5),
    ] {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let mut bucket = AcceptRateLimiter::new(clock.clone(), limits);
        for _ in 0..burst {
            assert!(bucket.admit());
        }
        assert!(!bucket.admit());
        clock.advance(Duration::from_millis(interval - 1)).unwrap();
        assert!(!bucket.admit());
        clock.advance(Duration::from_millis(1)).unwrap();
        assert!(bucket.admit());
        assert!(!bucket.admit());
        clock.advance(Duration::from_secs(100)).unwrap();
        for _ in 0..burst {
            assert!(bucket.admit());
        }
        assert!(!bucket.admit());
    }
}
