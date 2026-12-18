use super::*;
use router_clock::ManualClock;

#[test]
fn buckets_refill_on_the_injected_clock_without_banking_idle_time() {
    for (kind, burst, interval) in [(SocketKind::Mint, 10, 500), (SocketKind::Broker, 16, 250)] {
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let mut bucket = AcceptRateLimiter::new(clock.clone(), kind.limits());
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
