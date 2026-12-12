//! Local native account selection, reservation custody and dispatch fencing.
#![forbid(unsafe_code)]
pub mod native_sign_in;
pub mod profile_lock;
mod quota_inspector;
mod runtime_slots;

use acp_provider_adapters::antigravity_profile_adapter::{AntigravityCliPort, UsageBucket};
pub use codex_router_selection::antigravity_account_selection::ModelFamily;
use codex_router_selection::antigravity_account_selection::{
    AccountEligibility, AccountQuotaSnapshot, Candidate, ExhaustionMark, FamilyQuotaReading,
    QuotaWindowBucket, SelectionError, family_capacity, select_antigravity_account,
};
use codex_router_state::{
    antigravity_accounts::{AccountAuthState, AntigravityAccount, EnrolledPrincipal},
    sqlite::AsyncSqliteStateStore,
};
use router_clock::RuntimeClock;
pub use runtime_slots::RuntimeSlots;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use uuid::Uuid;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
const PROBE_LIMIT: Duration = Duration::from_secs(12);

#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    #[error("all eligible Antigravity accounts are creating conversations")]
    Busy,
    #[error(
        "Antigravity account '{0}' needs sign-in with its original principal. Run codex-router account antigravity login --label {0}"
    )]
    Authentication(String),
    #[error("Antigravity account '{0}' is currently re-authenticating")]
    Reauthenticating(String),
    #[error("no eligible Antigravity account: {0}")]
    NoEligible(String),
    #[error("Antigravity account runtime unavailable")]
    Unavailable,
}

#[derive(Default)]
struct Health {
    snapshot: Option<AccountQuotaSnapshot>,
    marks: HashMap<ModelFamily, ExhaustionMark>,
    live: HashSet<String>,
    creating: bool,
    retired: bool,
}
#[derive(Default)]
struct PoolState {
    profiles: HashMap<Uuid, Health>,
    pins: HashMap<String, Uuid>,
    family: HashMap<String, ModelFamily>,
    details: std::collections::BTreeMap<Uuid, String>,
}
pub struct AntigravityAccountPool {
    accounts: HashMap<Uuid, AntigravityAccount>,
    root: PathBuf,
    store: Arc<AsyncSqliteStateStore>,
    clock: Arc<dyn RuntimeClock>,
    cli: Arc<dyn AntigravityCliPort>,
    state: Mutex<PoolState>,
}

pub struct DispatchLease {
    _lock: File,
    pub revision: i64,
}

pub struct AccountReservationGuard {
    pool: Arc<AntigravityAccountPool>,
    id: Uuid,
    pub lease: DispatchLease,
    session: Mutex<Option<String>>,
    survived: std::sync::atomic::AtomicBool,
}
impl AccountReservationGuard {
    pub fn id(&self) -> Uuid {
        self.id
    }
    pub fn record_pin(&self, session: String) -> Result<(), PoolError> {
        let mut state = lock(&self.pool.state);
        let std::collections::hash_map::Entry::Vacant(pin) = state.pins.entry(session.clone())
        else {
            return Err(PoolError::Unavailable);
        };
        pin.insert(self.id);
        *lock(&self.session) = Some(session);
        Ok(())
    }
    pub fn commit_to_live_session(&self) {
        self.survived
            .store(true, std::sync::atomic::Ordering::Release);
    }
}
impl Drop for AccountReservationGuard {
    fn drop(&mut self) {
        let mut state = lock(&self.pool.state);
        state.profiles.entry(self.id).or_default().creating = false;
        if let Some(session) = lock(&self.session).take() {
            if self.survived.load(std::sync::atomic::Ordering::Acquire) {
                state
                    .profiles
                    .entry(self.id)
                    .or_default()
                    .live
                    .insert(session);
                return;
            }
            state.pins.remove(&session);
            state.family.remove(&session);
        }
    }
}

fn reading(buckets: Option<Vec<UsageBucket>>) -> FamilyQuotaReading {
    buckets.map_or(FamilyQuotaReading::Unknown, |values| {
        FamilyQuotaReading::Known(
            values
                .into_iter()
                .map(|bucket| QuotaWindowBucket {
                    id: bucket.id,
                    window: bucket.window,
                    remaining_fraction: bucket.remaining_fraction,
                    reset_at: bucket.reset_time,
                    disabled: bucket.disabled,
                })
                .collect(),
        )
    })
}

impl AntigravityAccountPool {
    pub async fn open(
        root: PathBuf,
        clock: Arc<dyn RuntimeClock>,
        cli: Arc<dyn AntigravityCliPort>,
    ) -> Result<Arc<Self>, PoolError> {
        let store =
            AsyncSqliteStateStore::open(&codex_router_state::provider_proxy_database_path(&root))
                .await
                .map_err(|_| PoolError::Unavailable)?;
        let accounts = store
            .antigravity_accounts()
            .await
            .map_err(|_| PoolError::Unavailable)?
            .into_iter()
            .map(|account| (account.account_id.uuid(), account))
            .collect();
        Ok(Arc::new(Self {
            accounts,
            root,
            store: Arc::new(store),
            clock,
            cli,
            state: Mutex::default(),
        }))
    }
    pub fn accounts(&self) -> impl Iterator<Item = &AntigravityAccount> {
        self.accounts.values()
    }
    pub fn account(&self, id: Uuid) -> Result<&AntigravityAccount, PoolError> {
        self.accounts.get(&id).ok_or(PoolError::Unavailable)
    }
    pub fn pin(&self, session: &str) -> Result<Uuid, PoolError> {
        lock(&self.state)
            .pins
            .get(session)
            .copied()
            .ok_or(PoolError::Unavailable)
    }
    pub fn record_pin(&self, session: String, id: Uuid) -> Result<(), PoolError> {
        self.account(id)?;
        if *lock(&self.state).pins.entry(session).or_insert(id) != id {
            return Err(PoolError::Unavailable);
        }
        Ok(())
    }
    pub fn set_session_family(&self, session: String, family: ModelFamily) {
        lock(&self.state).family.insert(session, family);
    }
    pub fn record_live(&self, id: Uuid, session: String) {
        lock(&self.state)
            .profiles
            .entry(id)
            .or_default()
            .live
            .insert(session);
    }
    pub fn was_live(&self, id: Uuid, session: &str) -> bool {
        lock(&self.state)
            .profiles
            .get(&id)
            .is_some_and(|profile| profile.live.contains(session))
    }
    pub fn retire_session(&self, session: &str) {
        let mut state = lock(&self.state);
        if let Some(id) = state.pins.get(session).copied() {
            state.profiles.entry(id).or_default().live.remove(session);
        }
    }
    pub fn set_retired(&self, id: Uuid, retired: bool) {
        lock(&self.state).profiles.entry(id).or_default().retired = retired;
    }
    pub fn take_detail(&self, correlation: Uuid) -> Option<String> {
        lock(&self.state).details.remove(&correlation)
    }
    pub async fn dispatch_lease(&self, id: Uuid) -> Result<DispatchLease, PoolError> {
        let account = self.account(id)?;
        let root = self.root.clone();
        let label = || account.label.as_str().to_owned();
        let file = router_clock::timeout(
            &*self.clock,
            PROBE_LIMIT,
            tokio::task::spawn_blocking(move || profile_lock::lock_shared(&root, id)),
        )
        .await
        .map_err(|_| PoolError::Unavailable)?
        .map_err(|_| PoolError::Unavailable)?
        .map_err(|_| PoolError::Reauthenticating(label()))?;
        let fence = self
            .store
            .read_auth_fence(account.account_id)
            .await
            .map_err(|_| PoolError::Unavailable)?;
        match fence.state {
            AccountAuthState::Valid => {}
            AccountAuthState::Reauthenticating(_) => {
                return Err(PoolError::Reauthenticating(label()));
            }
            AccountAuthState::PrincipalMismatch | AccountAuthState::NeedsSignIn => {
                return Err(PoolError::Authentication(label()));
            }
        }
        let principal = router_clock::timeout(
            &*self.clock,
            PROBE_LIMIT,
            self.cli.status(account.profile_home.path()),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
        .and_then(|v| EnrolledPrincipal::from_status(&v).ok());
        if principal.as_ref() != Some(&account.principal) {
            return Err(PoolError::Authentication(label()));
        }
        Ok(DispatchLease {
            _lock: file,
            revision: fence.revision,
        })
    }

    async fn refresh(&self, id: Uuid, family: ModelFamily) {
        let now = self.clock.utc_now();
        {
            let mut state = lock(&self.state);
            let health = state.profiles.entry(id).or_default();
            if health.marks.get(&family).is_some_and(|m| m.expired(now)) {
                health.marks.remove(&family);
            } else if health
                .snapshot
                .as_ref()
                .is_some_and(|s| !s.needs_refresh(family, now))
            {
                return;
            }
        }
        let Ok(account) = self.account(id) else {
            return;
        };
        let usage = router_clock::timeout(
            &*self.clock,
            PROBE_LIMIT,
            self.cli.usage(account.profile_home.path()),
        )
        .await;
        let mut state = lock(&self.state);
        let health = state.profiles.entry(id).or_default();
        if health.snapshot.as_ref().is_some_and(|s| s.read_at > now) {
            return;
        }
        health.snapshot = usage
            .ok()
            .and_then(Result::ok)
            .map(|usage| AccountQuotaSnapshot {
                read_at: now,
                gemini: reading(usage.gemini),
                third_party: reading(usage.third_party),
            });
        health.marks.retain(|family, mark| {
            !matches!(
                family_capacity(health.snapshot.as_ref(), Some(*mark), *family, now),
                codex_router_selection::antigravity_account_selection::Capacity::Known(_)
            )
        });
    }

    pub async fn select_and_reserve(
        self: &Arc<Self>,
        family: ModelFamily,
    ) -> Result<AccountReservationGuard, PoolError> {
        let mut leases = HashMap::new();
        let mut failures = Vec::new();
        for (&id, account) in &self.accounts {
            match self.dispatch_lease(id).await {
                Ok(lease) => {
                    self.refresh(id, family).await;
                    leases.insert(id, lease);
                }
                Err(error) => failures.push(format!("{} ({error})", account.label.as_str())),
            }
        }
        let mut state = lock(&self.state);
        let now = self.clock.utc_now();
        let candidates = leases
            .keys()
            .map(|&id| {
                let health = state.profiles.entry(id).or_default();
                let capacity = family_capacity(
                    health.snapshot.as_ref(),
                    health.marks.get(&family).copied(),
                    family,
                    now,
                );
                Candidate {
                    account_id: id,
                    eligibility: if health.retired {
                        AccountEligibility::RuntimeUnavailable
                    } else {
                        AccountEligibility::Available(capacity)
                    },
                    live_sessions: health.live.len(),
                    create_in_flight: health.creating,
                }
            })
            .collect::<Vec<_>>();
        let id = match select_antigravity_account(&candidates) {
            Ok(id) => id,
            Err(SelectionError::AllEligibleAccountsCreating) => return Err(PoolError::Busy),
            Err(SelectionError::NoEligibleAccount(reasons)) => {
                for (id, reason) in reasons {
                    failures.push(format!("{} ({reason:?})", self.account(id)?.label.as_str()));
                }
                return Err(PoolError::NoEligible(failures.join(", ")));
            }
        };
        let lease = leases.remove(&id).ok_or(PoolError::Unavailable)?;
        state.profiles.entry(id).or_default().creating = true;
        Ok(AccountReservationGuard {
            pool: self.clone(),
            id,
            lease,
            session: Mutex::default(),
            survived: Default::default(),
        })
    }
}
