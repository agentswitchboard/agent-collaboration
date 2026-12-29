//! Local native account selection, reservation custody and dispatch fencing.
#![forbid(unsafe_code)]
mod account_pool_slots;
mod account_slot_machine;
mod account_slot_table;
pub use account_slot_machine::{
    AccountSlotEffect, AccountSlotEvent, AccountSlotMachine, AccountSlotRefusal, AccountSlotState,
    DoorEpoch,
};
pub use account_slot_table::AccountSlotTable;
pub mod native_sign_in;
pub mod profile_lock;
mod prompt_fence;
mod quota_inspector;
pub use prompt_fence::PromptFenceAction;
#[cfg(test)]
#[path = "account_probe_test.rs"]
mod probe_tests;
#[cfg(feature = "test-support")]
pub mod test_support;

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
use provider_session_machines::session_owner::SessionOwnerReply;
use router_clock::RuntimeClock;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Maximum wait for a concurrent create to release an eligible profile.
pub const DEFAULT_CREATE_WAIT_BUDGET: Duration = Duration::from_secs(15);
const PROBE_LIMIT: Duration = Duration::from_secs(12);
// Enrollment precedes boot. Only a bound runtime has a nonzero epoch.
const UNBOUND_DOOR_EPOCH: DoorEpoch = DoorEpoch(0);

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
    #[error("Antigravity endpoint retired; restart the Host to relaunch it")]
    EndpointRetired,
    #[error("Antigravity profile '{0}' runtime retired; sign in again or restart the Host")]
    RuntimeRetired(String),
    #[error("Antigravity account runtime unavailable")]
    Unavailable,
}

struct Health {
    snapshot: Option<AccountQuotaSnapshot>,
    marks: HashMap<ModelFamily, ExhaustionMark>,
    live: HashSet<String>,
    creating: bool,
    slot: AccountSlotState,
    verified_revision: Option<i64>,
}
impl Health {
    fn enrolled(revision: i64) -> Self {
        Self {
            snapshot: None,
            marks: HashMap::new(),
            live: HashSet::new(),
            creating: false,
            slot: AccountSlotMachine::live_at_boot(revision, UNBOUND_DOOR_EPOCH, 0),
            verified_revision: None,
        }
    }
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
    endpoint_retired: watch::Sender<bool>,
    create_released: Notify,
}

pub struct DispatchLease {
    _lock: File,
    account_id: Uuid,
    pub revision: i64,
}

impl DispatchLease {
    /// Duplicate the file descriptor that holds the shared profile lock.
    pub fn try_clone_lock(&self) -> Result<Self, PoolError> {
        Ok(Self {
            _lock: self._lock.try_clone().map_err(|_| PoolError::Unavailable)?,
            account_id: self.account_id,
            revision: self.revision,
        })
    }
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
        {
            let mut state = lock(&self.pool.state);
            if let Some(profile) = state.profiles.get_mut(&self.id) {
                profile.creating = false;
                if let Some(session) = lock(&self.session).take() {
                    if self.survived.load(std::sync::atomic::Ordering::Acquire) {
                        profile.live.insert(session);
                    } else {
                        state.pins.remove(&session);
                        state.family.remove(&session);
                    }
                }
            }
        }
        self.pool.create_released.notify_waiters();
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
        let accounts: HashMap<_, _> = store
            .antigravity_accounts()
            .await
            .map_err(|_| PoolError::Unavailable)?
            .into_iter()
            .map(|account| (account.account_id.uuid(), account))
            .collect();
        let profiles = accounts
            .iter()
            .map(|(&id, account)| (id, Health::enrolled(account.fence.revision)))
            .collect();
        Ok(Arc::new(Self {
            accounts,
            root,
            store: Arc::new(store),
            clock,
            cli,
            state: Mutex::new(PoolState {
                profiles,
                ..PoolState::default()
            }),
            endpoint_retired: watch::Sender::new(false),
            create_released: Notify::new(),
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
        if let Some(profile) = lock(&self.state).profiles.get_mut(&id) {
            profile.live.insert(session);
        }
    }
    fn was_live(&self, id: Uuid, session: &str) -> bool {
        lock(&self.state)
            .profiles
            .get(&id)
            .is_some_and(|profile| profile.live.contains(session))
    }
    pub fn prompt_fence_action(
        &self,
        id: Uuid,
        session: &str,
        has_active_owner: bool,
    ) -> PromptFenceAction {
        prompt_fence::decide_prompt_fence(self.was_live(id, session), has_active_owner)
    }
    pub fn prompt_restore_decision(
        &self,
        reply: Option<&SessionOwnerReply>,
    ) -> Result<(), PoolError> {
        if prompt_fence::is_restored_reply(reply) {
            Ok(())
        } else {
            Err(PoolError::Unavailable)
        }
    }
    pub fn retire_session(&self, session: &str) {
        let mut state = lock(&self.state);
        if let Some(id) = state.pins.get(session).copied()
            && let Some(profile) = state.profiles.get_mut(&id)
        {
            profile.live.remove(session);
        }
    }
    pub fn take_detail(&self, correlation: Uuid) -> Option<String> {
        lock(&self.state).details.remove(&correlation)
    }
    pub async fn dispatch_lease(&self, id: Uuid) -> Result<DispatchLease, PoolError> {
        self.probe_account(id, None).await
    }

    /// Reuse principal verification for this exact revision without running a CLI probe.
    pub async fn try_live_dispatch_lease(
        &self,
        id: Uuid,
        expected_revision: i64,
    ) -> Result<DispatchLease, PoolError> {
        let account = self.account(id)?;
        let file = self.lock_dispatch_profile(id, account).await?;
        let revision = self.read_dispatch_fence(account).await?;
        if revision != expected_revision
            || lock(&self.state)
                .profiles
                .get(&id)
                .and_then(|health| health.verified_revision)
                != Some(expected_revision)
        {
            return Err(PoolError::Unavailable);
        }
        Ok(DispatchLease {
            _lock: file,
            account_id: id,
            revision,
        })
    }

    async fn lock_dispatch_profile(
        &self,
        id: Uuid,
        account: &AntigravityAccount,
    ) -> Result<File, PoolError> {
        let root = self.root.clone();
        router_clock::timeout(
            &*self.clock,
            PROBE_LIMIT,
            tokio::task::spawn_blocking(move || profile_lock::lock_shared(&root, id)),
        )
        .await
        .map_err(|_| PoolError::Unavailable)?
        .map_err(|_| PoolError::Unavailable)?
        .map_err(|_| PoolError::Reauthenticating(account.label.as_str().to_owned()))
    }

    async fn read_dispatch_fence(&self, account: &AntigravityAccount) -> Result<i64, PoolError> {
        let fence = self
            .store
            .read_auth_fence(account.account_id)
            .await
            .map_err(|_| PoolError::Unavailable)?;
        let label = || account.label.as_str().to_owned();
        match fence.state {
            AccountAuthState::Valid => Ok(fence.revision),
            AccountAuthState::Reauthenticating(_) => Err(PoolError::Reauthenticating(label())),
            AccountAuthState::PrincipalMismatch | AccountAuthState::NeedsSignIn => {
                Err(PoolError::Authentication(label()))
            }
        }
    }

    async fn probe_account(
        &self,
        id: Uuid,
        selection: Option<ModelFamily>,
    ) -> Result<DispatchLease, PoolError> {
        let account = self.account(id)?;
        let file = self.lock_dispatch_profile(id, account).await?;
        let revision = self.read_dispatch_fence(account).await?;
        let now = self.clock.utc_now();
        let refresh = selection.is_some_and(|family| {
            let state = lock(&self.state);
            let health = state.profiles.get(&id);
            health
                .and_then(|h| h.marks.get(&family))
                .is_some_and(|mark| mark.expired(now))
                || health
                    .and_then(|h| h.snapshot.as_ref())
                    .is_none_or(|s| s.needs_refresh(family, now))
        });
        let verify = async {
            if selection.is_none()
                && lock(&self.state)
                    .profiles
                    .get(&id)
                    .and_then(|health| health.verified_revision)
                    == Some(revision)
            {
                return Ok(());
            }
            let principal = router_clock::timeout(
                &*self.clock,
                PROBE_LIMIT,
                self.cli.status(account.profile_home.path()),
            )
            .await
            .map_err(|_| PoolError::Unavailable)?
            .map_err(|_| PoolError::Unavailable)?
            .and_then(|v| EnrolledPrincipal::from_status(&v).ok());
            let mut state = lock(&self.state);
            let health = state.profiles.get_mut(&id).ok_or(PoolError::Unavailable)?;
            if principal.as_ref() != Some(&account.principal) {
                health.verified_revision = None;
                return Err(PoolError::Authentication(account.label.as_str().to_owned()));
            }
            health.verified_revision = Some(revision);
            Ok(())
        };
        if refresh {
            // A failed status cancels any pending usage probe. Publish only after verification.
            let read_usage = async {
                let usage = router_clock::timeout(
                    &*self.clock,
                    PROBE_LIMIT,
                    self.cli.usage(account.profile_home.path()),
                )
                .await;
                Ok(usage.ok().and_then(Result::ok))
            };
            let ((), usage) = tokio::try_join!(verify, read_usage)?;
            self.record_usage(id, now, usage);
        } else {
            verify.await?;
        }
        Ok(DispatchLease {
            _lock: file,
            account_id: id,
            revision,
        })
    }

    fn record_usage(
        &self,
        id: Uuid,
        now: chrono::DateTime<chrono::Utc>,
        usage: Option<acp_provider_adapters::antigravity_profile_adapter::Usage>,
    ) {
        let mut state = lock(&self.state);
        let Some(health) = state.profiles.get_mut(&id) else {
            return;
        };
        if health.snapshot.as_ref().is_some_and(|s| s.read_at > now) {
            return;
        }
        health.snapshot = usage.map(|usage| AccountQuotaSnapshot {
            read_at: now,
            gemini: reading(usage.gemini),
            third_party: reading(usage.third_party),
        });
        health.marks.retain(|family, mark| {
            !mark.expired(now)
                && !matches!(
                    family_capacity(health.snapshot.as_ref(), Some(*mark), *family, now),
                    codex_router_selection::antigravity_account_selection::Capacity::Known(_)
                )
        });
    }

    /// Retry only contention. Each retry checks eligibility and obtains fresh dispatch leases.
    pub async fn select_and_reserve_waiting(
        self: &Arc<Self>,
        family: ModelFamily,
        wait_budget: Duration,
    ) -> Result<AccountReservationGuard, PoolError> {
        let deadline = self.clock.monotonic_now() + wait_budget;
        loop {
            // A guard can drop between the selection decision and polling this wait.
            let notified = self.create_released.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match self.select_and_reserve(family).await {
                Err(PoolError::Busy) => {}
                other => return other,
            }
            if self.clock.monotonic_now() >= deadline {
                return Err(PoolError::Busy);
            }
            tokio::select! {
                () = &mut notified => continue,
                () = self.clock.sleep_until(deadline) => return Err(PoolError::Busy),
            }
        }
    }

    pub async fn select_and_reserve(
        self: &Arc<Self>,
        family: ModelFamily,
    ) -> Result<AccountReservationGuard, PoolError> {
        if self.is_endpoint_retired() {
            return Err(PoolError::EndpointRetired);
        }
        let probes = self
            .accounts
            .keys()
            .copied()
            .map(|id| async move { (id, self.probe_account(id, Some(family)).await) });
        let mut results = futures_util::future::join_all(probes).await;
        results.sort_unstable_by_key(|(id, _)| *id);
        let mut leases = std::collections::BTreeMap::new();
        let mut failures = Vec::new();
        for (id, result) in results {
            match result {
                Ok(lease) => {
                    leases.insert(id, lease);
                }
                Err(error) => failures.push((
                    id,
                    format!("{} ({error})", self.account(id)?.label.as_str()),
                )),
            }
        }
        let mut state = lock(&self.state);
        let now = self.clock.utc_now();
        // An exit during the probes can retire the endpoint. Sample under the slot lock.
        if self.is_endpoint_retired() {
            return Err(PoolError::EndpointRetired);
        }
        let candidates = leases
            .iter()
            .filter_map(|(&id, lease)| {
                let health = state.profiles.get(&id)?;
                let capacity = family_capacity(
                    health.snapshot.as_ref(),
                    health.marks.get(&family).copied(),
                    family,
                    now,
                );
                Some(Candidate {
                    account_id: id,
                    eligibility: match health.slot {
                        AccountSlotState::Retired { revision, .. } if lease.revision > revision => {
                            AccountEligibility::Available(capacity)
                        }
                        AccountSlotState::Retired { .. }
                        | AccountSlotState::Live {
                            door_epoch: UNBOUND_DOOR_EPOCH,
                            ..
                        } => AccountEligibility::RuntimeUnavailable,
                        AccountSlotState::Live { .. } | AccountSlotState::Replacing { .. } => {
                            AccountEligibility::Available(capacity)
                        }
                    },
                    live_sessions: health.live.len(),
                    create_in_flight: health.creating,
                })
            })
            .collect::<Vec<_>>();
        let id = match select_antigravity_account(&candidates) {
            Ok(id) => id,
            Err(SelectionError::AllEligibleAccountsCreating) => return Err(PoolError::Busy),
            Err(SelectionError::NoEligibleAccount(reasons)) => {
                for (id, reason) in reasons {
                    failures.push((
                        id,
                        format!("{} ({reason:?})", self.account(id)?.label.as_str()),
                    ));
                }
                failures.sort_unstable_by_key(|(id, _)| *id);
                let reasons = failures
                    .into_iter()
                    .map(|(_, reason)| reason)
                    .collect::<Vec<_>>();
                return Err(PoolError::NoEligible(reasons.join(", ")));
            }
        };
        let lease = leases.remove(&id).ok_or(PoolError::Unavailable)?;
        state
            .profiles
            .get_mut(&id)
            .ok_or(PoolError::Unavailable)?
            .creating = true;
        Ok(AccountReservationGuard {
            pool: self.clone(),
            id,
            lease,
            session: Mutex::default(),
            survived: Default::default(),
        })
    }
}
