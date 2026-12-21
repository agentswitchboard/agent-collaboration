//! Issuer key decoding and one-minute retention, separate from legacy Access.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use fleet_contracts::{IssuerKeyId, IssuerKeysUnavailable};
use fleet_runtime_ports::{MlDsa65PublicKey, RawJwks, canonical_uuid_v7};
use serde::Deserialize;
use state_machine_core::{
    EventTag, RefusalTag, StateMachine, StateMachineResult, StateTag, Transition, TransitionError,
};
use std::sync::{Arc, Mutex};

const MAXIMUM_KEY_AGE_SECONDS: u64 = 60;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
pub(crate) const FORCED_REFRESH_COOLDOWN_MS: i64 = 30_000;

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct IssuerVerificationKey {
    public_key: Arc<MlDsa65PublicKey>,
}

impl IssuerVerificationKey {
    pub(crate) fn public_key(&self) -> &MlDsa65PublicKey {
        &self.public_key
    }
}

#[derive(Eq, PartialEq)]
pub(crate) struct IssuerKeySet {
    order: KeySetOrder,
    keys: Vec<(IssuerKeyId, IssuerVerificationKey)>,
}

pub(crate) struct IssuerKeyFetch {
    pub(crate) source: String,
    pub(crate) started_at: DateTime<Utc>,
    pub(crate) outcome: Option<Result<(), (DateTime<Utc>, IssuerKeysUnavailable)>>,
}

// Serde's derived struct reader also accepts positional arrays. Each JWKS
// record must be a JSON object, with duplicate and unknown fields refused.
struct JwksObject<Record>(Record);

impl<'de, Record: Deserialize<'de>> Deserialize<'de> for JwksObject<Record> {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        approval_request_protocol::decode_named_map(input).map(Self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishedIssuerKeys {
    keys: Vec<JwksObject<PublishedIssuerKey>>,
    key_set_order: JwksObject<KeySetOrder>,
}

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(deny_unknown_fields)]
struct KeySetOrder {
    restore_epoch: u64,
    generation: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishedIssuerKey {
    kid: IssuerKeyId,
    kty: String,
    alg: String,
    #[serde(rename = "use")]
    key_use: String,
    #[serde(rename = "pub")]
    public_key_base64: String,
}

impl IssuerKeySet {
    fn decode(bytes: &[u8]) -> Result<Self, IssuerKeysUnavailable> {
        let malformed = IssuerKeysUnavailable::MalformedKeySet;
        let JwksObject(published): JwksObject<PublishedIssuerKeys> =
            serde_json::from_slice(bytes).map_err(|_| malformed)?;
        let JwksObject(order) = published.key_set_order;
        if !(1..=3).contains(&published.keys.len())
            || order.restore_epoch > MAX_SAFE_INTEGER
            || order.generation > MAX_SAFE_INTEGER
        {
            return Err(malformed);
        }
        let mut keys = Vec::with_capacity(published.keys.len());
        for JwksObject(key) in published.keys {
            if key.kty != "AKP"
                || key.alg != "ML-DSA-65"
                || key.key_use != "sig"
                || !canonical_uuid_v7(key.kid.as_str())
                || keys.iter().any(|(id, _)| id == &key.kid)
                || key.public_key_base64.len() != 2_603
            {
                return Err(malformed);
            }
            // URL_SAFE_NO_PAD rejects both padding and nonzero trailing bits.
            let bytes = URL_SAFE_NO_PAD
                .decode(key.public_key_base64)
                .map_err(|_| malformed)?;
            let public_key = Arc::new(MlDsa65PublicKey::try_from(bytes).map_err(|_| malformed)?);
            keys.push((key.kid, IssuerVerificationKey { public_key }));
        }
        Ok(Self { order, keys })
    }

    pub(crate) fn key(&self, key_id: &IssuerKeyId) -> Option<&IssuerVerificationKey> {
        self.keys
            .iter()
            .find_map(|(id, key)| (id == key_id).then_some(key))
    }
}

#[derive(Default)]
pub struct IssuerKeyCache {
    cached: Mutex<IssuerCacheState>,
    /// Held for the length of one fetch, so concurrent misses share it.
    refresh: futures_util::lock::Mutex<Option<IssuerKeyFetch>>,
    /// Fetches finished, successful or not; a waiter that sees it move reuses the result.
    finished_fetches: std::sync::atomic::AtomicU64,
    #[cfg(feature = "test-support")]
    unavailable: Mutex<Option<IssuerCacheOperation>>,
}

#[cfg(feature = "test-support")]
#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssuerCacheOperation {
    Read,
    Remember,
}

#[derive(Clone)]
pub(crate) struct CachedIssuerKeys {
    source: Arc<str>,
    keys: Arc<IssuerKeySet>,
    expires_at: DateTime<Utc>,
    zero_age: bool,
}

impl CachedIssuerKeys {
    pub(crate) fn key(&self, key_id: &IssuerKeyId) -> Option<&IssuerVerificationKey> {
        self.keys.key(key_id)
    }

    /// These keys spend their entire fallback lifetime inside the refresh cooldown.
    pub(crate) fn allows_refresh_on_miss(&self) -> bool {
        !self.zero_age
    }
}

#[derive(Clone, Default)]
enum IssuerCacheState {
    #[default]
    Empty,
    Retained(CachedIssuerKeys),
}

#[derive(Clone)]
struct RememberSet(CachedIssuerKeys);

impl StateTag for IssuerCacheState {
    fn state_tag(&self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Retained(_) => "retained",
        }
    }
    fn is_terminal(&self) -> bool {
        false
    }
}

impl EventTag for RememberSet {
    fn event_tag(&self) -> &'static str {
        "rememberSet"
    }
}

#[derive(Debug, Eq, PartialEq)]
enum CacheRefusal {
    RegressiveKeySetOrder,
    ConflictingKeySetAtSameOrder,
}
impl RefusalTag for CacheRefusal {
    fn refusal_tag(&self) -> &'static str {
        match self {
            Self::RegressiveKeySetOrder => "regressiveKeySetOrder",
            Self::ConflictingKeySetAtSameOrder => "conflictingKeySetAtSameOrder",
        }
    }
}

struct IssuerCacheMachine;
impl StateMachine for IssuerCacheMachine {
    type State = IssuerCacheState;
    type Event = RememberSet;
    type Effect = ();
    type Error = CacheRefusal;

    fn transition(state: &IssuerCacheState, event: RememberSet) -> StateMachineResult<Self> {
        let next = event.0;
        if let IssuerCacheState::Retained(current) = state
            && current.source == next.source
        {
            match next.keys.order.cmp(&current.keys.order) {
                std::cmp::Ordering::Less => {
                    return Err(TransitionError::Domain(CacheRefusal::RegressiveKeySetOrder));
                }
                std::cmp::Ordering::Equal if next.keys != current.keys => {
                    return Err(TransitionError::Domain(
                        CacheRefusal::ConflictingKeySetAtSameOrder,
                    ));
                }
                std::cmp::Ordering::Equal | std::cmp::Ordering::Greater => {}
            }
        }
        Ok((IssuerCacheState::Retained(next), vec![]))
    }
    fn transitions() -> &'static [Transition] {
        &[
            Transition {
                from: "empty",
                event: "rememberSet",
                to: "retained",
                terminal: false,
            },
            Transition {
                from: "retained",
                event: "rememberSet",
                to: "retained",
                terminal: false,
            },
        ]
    }
}

impl IssuerKeyCache {
    #[cfg(feature = "test-support")]
    pub fn fail_next(&self, operation: IssuerCacheOperation) {
        *self
            .unavailable
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(operation);
    }

    #[cfg(feature = "test-support")]
    fn take_unavailable(
        &self,
        operation: IssuerCacheOperation,
    ) -> Result<(), IssuerKeysUnavailable> {
        let mut fault = self
            .unavailable
            .lock()
            .map_err(|_| IssuerKeysUnavailable::CacheUnavailable)?;
        if *fault == Some(operation) {
            *fault = None;
            Err(IssuerKeysUnavailable::CacheUnavailable)
        } else {
            Ok(())
        }
    }

    pub(crate) fn fresh(
        &self,
        configured_source: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<CachedIssuerKeys>, IssuerKeysUnavailable> {
        #[cfg(feature = "test-support")]
        self.take_unavailable(IssuerCacheOperation::Read)?;
        let cached = self
            .cached
            .lock()
            .map_err(|_| IssuerKeysUnavailable::CacheUnavailable)?;
        match &*cached {
            IssuerCacheState::Retained(entry)
                if entry.source.as_ref() == configured_source && now < entry.expires_at =>
            {
                Ok(Some(entry.clone()))
            }
            IssuerCacheState::Empty | IssuerCacheState::Retained(_) => Ok(None),
        }
    }

    /// The number of fetches finished so far; read it before waiting for the flight.
    pub(crate) fn finished_fetches(&self) -> u64 {
        self.finished_fetches
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until no other caller is fetching, then holds the flight.
    pub(crate) async fn enter_refresh(
        &self,
    ) -> futures_util::lock::MutexGuard<'_, Option<IssuerKeyFetch>> {
        self.refresh.lock().await
    }

    /// Called by the flight holder once its fetch has an outcome.
    pub(crate) fn finish_fetch(&self) {
        self.finished_fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn remember(
        &self,
        configured_source: String,
        response: RawJwks,
        received_at: DateTime<Utc>,
    ) -> Result<Arc<IssuerKeySet>, IssuerKeysUnavailable> {
        let keys = Arc::new(IssuerKeySet::decode(&response.body)?);
        let max_age = response
            .cache_control
            .as_deref()
            .and_then(|header| {
                header
                    .split(',')
                    .find_map(|part| part.trim().strip_prefix("max-age=")?.parse::<u64>().ok())
            })
            .unwrap_or(MAXIMUM_KEY_AGE_SECONDS)
            .min(MAXIMUM_KEY_AGE_SECONDS);
        let retention = if max_age == 0 {
            chrono::TimeDelta::milliseconds(FORCED_REFRESH_COOLDOWN_MS)
        } else {
            chrono::TimeDelta::seconds(
                i64::try_from(max_age).map_err(|_| IssuerKeysUnavailable::CacheUnavailable)?,
            )
        };
        let expires_at = received_at
            .checked_add_signed(retention)
            .ok_or(IssuerKeysUnavailable::CacheUnavailable)?;
        #[cfg(feature = "test-support")]
        self.take_unavailable(IssuerCacheOperation::Remember)?;
        let mut cached = self
            .cached
            .lock()
            .map_err(|_| IssuerKeysUnavailable::CacheUnavailable)?;
        let (replacement, _) = IssuerCacheMachine::transition(
            &cached,
            RememberSet(CachedIssuerKeys {
                source: configured_source.into(),
                keys: keys.clone(),
                expires_at,
                zero_age: max_age == 0,
            }),
        )
        .map_err(|reason| match reason {
            TransitionError::NotAllowed { .. } | TransitionError::Stale => {
                IssuerKeysUnavailable::CacheUnavailable
            }
            TransitionError::Domain(CacheRefusal::RegressiveKeySetOrder) => {
                IssuerKeysUnavailable::RegressiveKeySetOrder
            }
            TransitionError::Domain(reason @ CacheRefusal::ConflictingKeySetAtSameOrder) => {
                tracing::warn!(reason = reason.refusal_tag(), "issuer key set refused");
                IssuerKeysUnavailable::ConflictingKeySetAtSameOrder
            }
        })?;
        *cached = replacement;
        Ok(keys)
    }
}

#[cfg(test)]
#[path = "issuer_key_cache_test.rs"]
mod tests;
