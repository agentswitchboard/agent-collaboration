//! Refresh policy uses an event-driven source double and a controlled clock.
use super::resolve_issuer_key;
use crate::IssuerKeyCache;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::{Clock, SyncTime};
use fleet_runtime_ports::{IssuerKeySource, KeyFetchFailure, RawJwks};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    },
};
use tokio::sync::oneshot;

const NOW_MILLIS: i64 = 1_793_462_400_000;
const SOURCE: &str = "https://configured.example.invalid/jwks";

struct ControlledClock(AtomicI64);
impl Clock for ControlledClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

enum FetchStep {
    Answer(Result<RawJwks, KeyFetchFailure>),
    Held {
        entered: oneshot::Sender<()>,
        response: oneshot::Receiver<RawJwks>,
        received_at_millis: i64,
    },
}

struct ConfiguredSource {
    steps: Mutex<VecDeque<FetchStep>>,
    calls: AtomicUsize,
    clock: Arc<ControlledClock>,
}

impl ConfiguredSource {
    fn new(steps: Vec<FetchStep>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            calls: AtomicUsize::new(0),
            clock: Arc::new(ControlledClock(AtomicI64::new(NOW_MILLIS))),
        }
    }
}

impl IssuerKeySource for ConfiguredSource {
    fn configured_source(&self) -> &str {
        SOURCE
    }

    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let step = {
            self.steps
                .lock()
                .map_err(|_| KeyFetchFailure::Unreachable)?
                .pop_front()
                .ok_or(KeyFetchFailure::Unreachable)?
        };
        match step {
            FetchStep::Answer(answer) => answer,
            FetchStep::Held {
                entered,
                response,
                received_at_millis,
            } => {
                let _ = entered.send(());
                let response = response.await.map_err(|_| KeyFetchFailure::Unreachable)?;
                self.clock.0.store(received_at_millis, Ordering::SeqCst);
                Ok(response)
            }
        }
    }
}

fn key_id(value: &str) -> IssuerKeyId {
    IssuerKeyId::try_from(value.to_owned()).unwrap()
}

fn keys(identity: &str, public_key: [u8; 32]) -> RawJwks {
    RawJwks {
        body: serde_json::to_vec(&serde_json::json!({
            "keys":[{
                "kid":identity, "kty":"OKP", "crv":"Ed25519",
                "x":URL_SAFE_NO_PAD.encode(public_key)
            }]
        }))
        .unwrap(),
        cache_control: None,
    }
}

fn at(offset_millis: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp_millis(NOW_MILLIS + offset_millis).unwrap()
}

#[tokio::test]
async fn a_known_fresh_key_needs_no_second_fetch() {
    let source = ConfiguredSource::new(vec![FetchStep::Answer(Ok(keys("known", [1; 32])))]);
    let cache = IssuerKeyCache::default();
    for _ in 0..2 {
        let selected = resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("known"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selected.public_key(), &[1; 32]);
    }
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn an_unknown_cached_key_waits_out_the_cooldown_then_refetches_once() {
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Ok(keys("known", [1; 32]))),
        FetchStep::Answer(Ok(keys("known", [2; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("known"))
        .await
        .unwrap();
    // C1: inside the cooldown an unknown kid is refused with no fetch.
    source.clock.0.store(NOW_MILLIS + 29_999, Ordering::SeqCst);
    let refused =
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("missing")).await;
    assert!(matches!(refused, Ok(None)));
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    let refused =
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("missing")).await;
    assert!(matches!(refused, Ok(None)));
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_cold_unknown_key_never_fetches_twice() {
    let source = ConfiguredSource::new(vec![FetchStep::Answer(Ok(keys("known", [1; 32])))]);
    let refused = resolve_issuer_key(
        &source,
        &IssuerKeyCache::default(),
        source.clock.as_ref(),
        &key_id("missing"),
    )
    .await;
    assert!(matches!(refused, Ok(None)));
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
}

// C1 (security audit 6b9c1d57) replaces PD a01ff62d's per-request bound: a
// forced refresh happens at most once per 30 seconds across requests.
#[tokio::test]
async fn different_unknown_requests_share_one_forced_refresh_per_cooldown() {
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Ok(keys("known", [1; 32]))),
        FetchStep::Answer(Ok(keys("known", [1; 32]))),
        FetchStep::Answer(Ok(keys("known", [1; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("known"))
        .await
        .unwrap();
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    for unknown in ["first-missing", "second-missing", "third-missing"] {
        let refused =
            resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id(unknown)).await;
        assert!(matches!(refused, Ok(None)));
        assert_eq!(source.calls.load(Ordering::SeqCst), 2, "{unknown}");
    }
    resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("known"))
        .await
        .unwrap();
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_rotated_key_is_selected_from_the_forced_refresh_after_the_cooldown() {
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Ok(keys("old", [1; 32]))),
        FetchStep::Answer(Ok(keys("new", [8; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("old"))
        .await
        .unwrap();
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    let selected = resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("new"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(selected.public_key(), &[8; 32]);
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

/// Callers that miss while one fetch is in flight wait for it and reuse its keys.
#[tokio::test]
async fn concurrent_cold_misses_share_one_fetch() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = Arc::new(ConfiguredSource::new(vec![FetchStep::Held {
        entered: entered_sender,
        response: response_receiver,
        received_at_millis: NOW_MILLIS,
    }]));
    let cache = Arc::new(IssuerKeyCache::default());
    let resolve = |kid: &'static str| {
        let source = source.clone();
        let cache = cache.clone();
        tokio::spawn(async move {
            resolve_issuer_key(&*source, &cache, source.clock.as_ref(), &key_id(kid)).await
        })
    };
    let first = resolve("known");
    entered_receiver.await.unwrap();
    let waiting = [resolve("known"), resolve("missing")];
    tokio::task::yield_now().await;
    assert!(response_sender.send(keys("known", [5; 32])).is_ok());
    assert_eq!(
        first.await.unwrap().unwrap().unwrap().public_key(),
        &[5; 32]
    );
    let [known, missing] = waiting;
    assert_eq!(
        known.await.unwrap().unwrap().unwrap().public_key(),
        &[5; 32]
    );
    assert!(missing.await.unwrap().unwrap().is_none());
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failed_expiry_refresh_never_falls_back_to_old_keys() {
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Err(KeyFetchFailure::Unreachable)),
        FetchStep::Answer(Ok(keys("old", [2; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    cache
        .remember(SOURCE.to_owned(), keys("old", [1; 32]), at(0))
        .unwrap();
    source.clock.0.store(NOW_MILLIS + 300_000, Ordering::SeqCst);
    let old = key_id("old");
    let resolve = || resolve_issuer_key(&source, &cache, source.clock.as_ref(), &old);
    assert!(matches!(
        resolve().await,
        Err(IssuerKeysUnavailable::Fetch {
            reason: KeyFetchFailure::Unreachable
        })
    ));
    source.clock.0.store(NOW_MILLIS + 329_999, Ordering::SeqCst);
    assert!(matches!(
        resolve().await,
        Err(IssuerKeysUnavailable::Fetch {
            reason: KeyFetchFailure::Unreachable
        })
    ));
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    source.clock.0.store(NOW_MILLIS + 330_000, Ordering::SeqCst);
    assert_eq!(resolve().await.unwrap().unwrap().public_key(), &[2; 32]);
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cache_lifetime_is_measured_from_the_key_response_receipt() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = Arc::new(ConfiguredSource::new(vec![FetchStep::Held {
        entered: entered_sender,
        response: response_receiver,
        received_at_millis: NOW_MILLIS + 100_000,
    }]));
    let cache = Arc::new(IssuerKeyCache::default());
    let resolving = {
        let source = source.clone();
        let cache = cache.clone();
        tokio::spawn(async move {
            resolve_issuer_key(&*source, &cache, source.clock.as_ref(), &key_id("known")).await
        })
    };
    entered_receiver.await.unwrap();
    assert!(response_sender.send(keys("known", [4; 32])).is_ok());
    let selected = resolving.await.unwrap().unwrap().unwrap();
    assert_eq!(selected.public_key(), &[4; 32]);
    assert!(cache.fresh(SOURCE, at(399_999)).unwrap().is_some());
    assert!(cache.fresh(SOURCE, at(400_000)).unwrap().is_none());
}

#[tokio::test]
async fn an_invalid_initial_receipt_clock_refuses_before_the_issuer_can_be_called() {
    let source = ConfiguredSource::new(vec![FetchStep::Answer(Ok(keys("known", [1; 32])))]);
    source.clock.0.store(i64::MAX, Ordering::SeqCst);

    assert!(matches!(
        resolve_issuer_key(
            &source,
            &IssuerKeyCache::default(),
            source.clock.as_ref(),
            &key_id("known")
        )
        .await,
        Err(IssuerKeysUnavailable::InvalidClock)
    ));
    assert_eq!(source.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_cold_failure_is_shared_and_throttled_until_backoff_elapses() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = Arc::new(ConfiguredSource::new(vec![
        FetchStep::Held {
            entered: entered_sender,
            response: response_receiver,
            received_at_millis: NOW_MILLIS + 10_000,
        },
        FetchStep::Answer(Ok(keys("known", [6; 32]))),
    ]));
    let cache = Arc::new(IssuerKeyCache::default());
    let resolve = || {
        let source = source.clone();
        let cache = cache.clone();
        tokio::spawn(async move {
            resolve_issuer_key(&*source, &cache, source.clock.as_ref(), &key_id("known")).await
        })
    };
    let leader = resolve();
    entered_receiver.await.unwrap();
    let waiter = resolve();
    tokio::task::yield_now().await;
    let malformed = RawJwks {
        body: b"{}".to_vec(),
        cache_control: None,
    };
    assert!(response_sender.send(malformed).is_ok());
    assert!(matches!(
        leader.await.unwrap(),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
    assert!(matches!(
        waiter.await.unwrap(),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
    source.clock.0.store(NOW_MILLIS + 39_999, Ordering::SeqCst);
    assert!(matches!(
        resolve().await.unwrap(),
        Err(IssuerKeysUnavailable::MalformedKeySet)
    ));
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    source.clock.0.store(NOW_MILLIS + 40_000, Ordering::SeqCst);
    assert_eq!(
        resolve().await.unwrap().unwrap().unwrap().public_key(),
        &[6; 32]
    );
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn rotation_waiter_uses_the_key_from_the_in_flight_fetch() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Ok(keys("old", [1; 32]))),
        FetchStep::Held {
            entered: entered_sender,
            response: response_receiver,
            received_at_millis: NOW_MILLIS + 30_005,
        },
    ]);
    let cache = IssuerKeyCache::default();
    let resolve = |kid| resolve_issuer_key(&source, &cache, source.clock.as_ref(), kid);
    let old = key_id("old");
    resolve(&old).await.unwrap().unwrap();
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    let rotated = key_id("new");
    let mut leader = std::pin::pin!(resolve(&rotated));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(leader.as_mut().poll(&mut context).is_pending());
    entered_receiver.await.unwrap();
    source.clock.0.store(NOW_MILLIS + 30_005, Ordering::SeqCst);
    let mut waiter = std::pin::pin!(resolve(&rotated));
    assert!(waiter.as_mut().poll(&mut context).is_pending());
    assert!(response_sender.send(keys("new", [8; 32])).is_ok());
    for result in [leader.await, waiter.await] {
        assert_eq!(result.unwrap().unwrap().public_key(), &[8; 32]);
    }
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_zero_ttl_result_serves_known_keys_and_throttles_unknown_keys_for_thirty_seconds() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = ConfiguredSource::new(vec![
        FetchStep::Held {
            entered: entered_sender,
            response: response_receiver,
            received_at_millis: NOW_MILLIS + 31_000,
        },
        FetchStep::Answer(Ok(keys("known", [2; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    let known = key_id("known");
    let resolve = || resolve_issuer_key(&source, &cache, source.clock.as_ref(), &known);
    let mut leader = std::pin::pin!(resolve());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(leader.as_mut().poll(&mut context).is_pending());
    entered_receiver.await.unwrap();
    let mut waiter = std::pin::pin!(resolve());
    assert!(waiter.as_mut().poll(&mut context).is_pending());
    let mut response = keys("known", [1; 32]);
    response.cache_control = Some("max-age=0".to_owned());
    assert!(response_sender.send(response).is_ok());
    for result in [leader.await, waiter.await] {
        assert_eq!(result.unwrap().unwrap().public_key(), &[1; 32]);
    }

    source.clock.0.store(NOW_MILLIS + 60_999, Ordering::SeqCst);
    assert_eq!(resolve().await.unwrap().unwrap().public_key(), &[1; 32]);
    assert!(
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("unknown"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    source.clock.0.store(NOW_MILLIS + 61_000, Ordering::SeqCst);
    assert_eq!(resolve().await.unwrap().unwrap().public_key(), &[2; 32]);
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn interrupted_cold_fetch_throttles_retries_for_thirty_seconds() {
    let (entered_sender, entered_receiver) = oneshot::channel();
    let (response_sender, response_receiver) = oneshot::channel();
    let source = ConfiguredSource::new(vec![
        FetchStep::Held {
            entered: entered_sender,
            response: response_receiver,
            received_at_millis: NOW_MILLIS,
        },
        FetchStep::Answer(Ok(keys("known", [7; 32]))),
    ]);
    let cache = IssuerKeyCache::default();
    let known = key_id("known");
    let resolve = || resolve_issuer_key(&source, &cache, source.clock.as_ref(), &known);
    {
        let mut interrupted = std::pin::pin!(resolve());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(interrupted.as_mut().poll(&mut context).is_pending());
        entered_receiver.await.unwrap();
    }
    assert!(response_sender.send(keys("known", [1; 32])).is_err());
    source.clock.0.store(NOW_MILLIS + 29_999, Ordering::SeqCst);
    assert!(matches!(
        resolve().await,
        Err(IssuerKeysUnavailable::RefreshThrottled)
    ));
    assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    assert_eq!(resolve().await.unwrap().unwrap().public_key(), &[7; 32]);
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
}

/// C1: the cooldown counts from the last fetch attempt. While the source is
/// failing, an unknown kid inside 30 s of that failed attempt makes no fetch.
#[tokio::test]
async fn a_failed_forced_refresh_starts_the_cooldown_too() {
    let source = ConfiguredSource::new(vec![
        FetchStep::Answer(Ok(keys("known", [1; 32]))),
        FetchStep::Answer(Err(KeyFetchFailure::Unreachable)),
        FetchStep::Answer(Err(KeyFetchFailure::Unreachable)),
    ]);
    let cache = IssuerKeyCache::default();
    resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("known"))
        .await
        .unwrap();
    source.clock.0.store(NOW_MILLIS + 30_000, Ordering::SeqCst);
    let failed =
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("missing")).await;
    assert!(matches!(failed, Err(IssuerKeysUnavailable::Fetch { .. })));
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    source.clock.0.store(NOW_MILLIS + 59_999, Ordering::SeqCst);
    let quiet =
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("missing")).await;
    assert!(matches!(quiet, Ok(None)));
    assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    source.clock.0.store(NOW_MILLIS + 60_000, Ordering::SeqCst);
    let retried =
        resolve_issuer_key(&source, &cache, source.clock.as_ref(), &key_id("missing")).await;
    assert!(matches!(retried, Err(IssuerKeysUnavailable::Fetch { .. })));
    assert_eq!(source.calls.load(Ordering::SeqCst), 3);
}
