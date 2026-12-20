#[cfg(feature = "test-support")]
use super::KEK_QUOTA_PER_GENERATION;
use super::{KekLedgerError, KekLedgerPort, KekLedgerStore};
use crate::registry_test_store::MemSqliteStore;
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use uuid::Uuid;

struct FixedClock(AtomicI64);
impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

struct SeqIds(AtomicU64);
impl IdSource for SeqIds {
    fn new_id(&self) -> Uuid {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        let ts = 1_861_920_000_000u64 + n;
        let bytes: [u8; 16] = [
            ((ts >> 40) & 0xff) as u8,
            ((ts >> 32) & 0xff) as u8,
            ((ts >> 24) & 0xff) as u8,
            ((ts >> 16) & 0xff) as u8,
            ((ts >> 8) & 0xff) as u8,
            (ts & 0xff) as u8,
            0x70,
            (n & 0xff) as u8,
            0x80,
            0x00,
            0x00,
            0x00,
            0x00,
            0x00,
            ((n >> 8) & 0xff) as u8,
            (n & 0xff) as u8,
        ];
        Uuid::from_bytes(bytes)
    }
}

#[tokio::test]
async fn kek_ledger_enforces_monotonic_floor_and_exact_quota() {
    let store = MemSqliteStore::open_registry().await;
    let clock = FixedClock(AtomicI64::new(1_861_920_000_000));
    let ids = SeqIds(AtomicU64::new(1));
    let ledger = KekLedgerStore::new(&store, &clock, &ids);

    assert_eq!(ledger.write_floor().await.expect("initial floor"), 0);
    let r1 = ledger.reserve(1).await.expect("gen 1 reserves");
    assert_eq!(r1.generation, 1);
    assert_eq!(ledger.reservations_committed(1).await.expect("count"), 1);

    // Monotonic floor raise: raising to 2 succeeds, attempting to lower to 1 keeps 2.
    assert_eq!(ledger.raise_write_floor(2).await.expect("raise 2"), 2);
    assert_eq!(ledger.raise_write_floor(1).await.expect("no lower"), 2);

    // Stale generation 1 is refused without incrementing its counter.
    assert_eq!(
        ledger.reserve(1).await.unwrap_err(),
        KekLedgerError::StaleKekWriter {
            write_generation: 1,
            write_floor_generation: 2,
        }
    );
    assert_eq!(ledger.reservations_committed(1).await.expect("still 1"), 1);

    // Generation 2 succeeds.
    assert_eq!(ledger.reserve(2).await.expect("gen 2").generation, 2);
    assert_eq!(ledger.reservations_committed(2).await.expect("count 2"), 1);
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn kek_ledger_quota_refuses_at_exact_2_to_28_ceiling() {
    use super::KekLedgerTestSupport as _;
    let store = MemSqliteStore::open_registry().await;
    let clock = FixedClock(AtomicI64::new(1_861_920_000_000));
    let ids = SeqIds(AtomicU64::new(1));
    let ledger = KekLedgerStore::new(&store, &clock, &ids);

    ledger
        .seed_reservation_count(3, KEK_QUOTA_PER_GENERATION - 1)
        .await
        .expect("seed Q-1");
    let last = ledger.reserve(3).await.expect("last slot succeeds");
    assert_eq!(last.generation, 3);
    assert_eq!(
        ledger.reservations_committed(3).await.expect("count"),
        KEK_QUOTA_PER_GENERATION
    );
    assert_eq!(
        ledger.reserve(3).await.unwrap_err(),
        KekLedgerError::KekQuotaExhausted { generation: 3 }
    );
    assert_eq!(
        ledger.reservations_committed(3).await.expect("unchanged"),
        KEK_QUOTA_PER_GENERATION
    );
}
