//! The account calls of a session on a managed account: choose, pin, acquire and admit.
//! They are the same for every harness that runs one worker per account. What differs
//! is behind `ManagedHarness`, and the shared controller makes every decision.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    HarnessAccountsError, HarnessAccountsRuntime, HostAccountAdapterRegistry,
    harness_accounts_composition::Hooks, harness_accounts_error::selection_refusal,
};
use router_clock::RuntimeClock;
use std::{sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, AccountRouterHookPort,
    DoorEpoch, ExhaustionScope, PersonId, PinnedModelLimit, ProfileAdminStatus,
    ProfileIneligibilityReason,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ControllerError, ManagedAccounts, PendingSessionReservation,
    PoolRequest, ReservationGuard, WorkerPoolError, WorkerPoolFuture,
};
use workspace_ids::SessionRef;

/// One harness's sessions and doors, as the shared account calls need them.
pub(crate) trait ManagedHarness: Send + Sync + 'static {
    const KIND: AccountHarnessKind;
    /// The separate limit this model spends, when the harness has one for it.
    fn model_limit(model: Option<&str>) -> Option<&'static str>;
    /// Every session a worker of this harness holds or is starting, on any account.
    fn active_sessions(&self) -> Result<Vec<SessionRef>, HarnessAccountsError>;
    /// Refused unless the session is live on exactly this worker.
    fn check_live(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
    ) -> Result<(), HarnessAccountsError>;
    /// When the pause after a crash of the account's program ends, if it is in one.
    fn crash_pause_ends_at_ms(
        &self,
        id: AccountProfileId,
    ) -> Result<Option<i64>, HarnessAccountsError>;
}

/// The owner's managed accounts of one harness on this machine.
pub(crate) struct ManagedHarnessAccounts<H, R = HostAccountAdapterRegistry, K = Hooks> {
    accounts: Arc<HarnessAccountsRuntime<R, K>>,
    harness: Arc<H>,
    owner: PersonId,
    clock: Arc<dyn RuntimeClock>,
}

/// The owner's request: their own accounts of the harness on this machine, the limit
/// the model spends, and every session live now.
struct OwnerRequest<'a> {
    scope: ExhaustionScope,
    owner: &'a PersonId,
    limit_id: Option<&'static str>,
    active: Vec<SessionRef>,
}
impl OwnerRequest<'_> {
    fn of_pool(&self) -> PoolRequest<'_> {
        PoolRequest {
            scope: &self.scope,
            requester: self.owner,
            limit_id: self.limit_id,
            active_sessions: &self.active,
        }
    }
}

impl<H, R, K> ManagedHarnessAccounts<H, R, K>
where
    H: ManagedHarness,
    R: AccountAdapterRegistry,
    K: AccountRouterHookPort,
{
    pub(crate) fn new(
        accounts: Arc<HarnessAccountsRuntime<R, K>>,
        harness: Arc<H>,
        owner: PersonId,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            accounts,
            harness,
            owner,
            clock,
        }
    }

    fn request(
        &self,
        limit_id: Option<&'static str>,
    ) -> Result<OwnerRequest<'_>, HarnessAccountsError> {
        Ok(OwnerRequest {
            scope: ExhaustionScope {
                machine_id: self.accounts.pins.machine.clone(),
                harness: H::KIND,
                owner_person_id: self.owner.clone(),
            },
            owner: &self.owner,
            limit_id,
            active: self.harness.active_sessions()?,
        })
    }

    /// The account a new session runs under. The pause after a crash refuses nothing by
    /// itself (D204): when no account may serve and the pause is all that stops one of
    /// them, this waits out the pause and chooses again.
    pub(crate) async fn select_for_create(
        &self,
        model: Option<&str>,
    ) -> Result<(AccountProfileId, PendingSessionReservation), HarnessAccountsError> {
        loop {
            let owner = self.request(H::model_limit(model))?;
            let request = owner.of_pool();
            let refusal = match self
                .accounts
                .controller()
                .select_for_new_session(&request)
                .await
            {
                Ok(pending) => return Ok((pending.profile_id(), pending)),
                Err(error) => selection_refusal(&request, error),
            };
            let Some(pause) = self.shortest_crash_pause(&request).await? else {
                return Err(refusal);
            };
            self.clock.sleep_for(pause).await;
        }
    }

    /// The shortest pause that is the only thing between an account and this request.
    async fn shortest_crash_pause(
        &self,
        request: &PoolRequest<'_>,
    ) -> Result<Option<Duration>, HarnessAccountsError> {
        let profiles = self
            .accounts
            .controller()
            .store()
            .list_profiles(H::KIND)
            .await?;
        let mut shortest = None;
        for profile in profiles.iter().filter(|profile| {
            profile.owner_person_id == self.owner
                && profile.admin_status == ProfileAdminStatus::Enabled
        }) {
            let Some(left) = self.crash_pause(profile.profile_id)? else {
                continue;
            };
            if shortest.is_none_or(|shortest| left < shortest)
                && self
                    .accounts
                    .controller()
                    .is_kept_out_only_by_its_worker(request, profile.profile_id)
                    .await?
            {
                shortest = Some(left);
            }
        }
        Ok(shortest)
    }

    /// What is left of the pause after a crash of the account's program, if it is in one.
    fn crash_pause(&self, id: AccountProfileId) -> Result<Option<Duration>, HarnessAccountsError> {
        let now_ms = self.clock.utc_now().timestamp_millis();
        Ok(self
            .harness
            .crash_pause_ends_at_ms(id)?
            .and_then(|ends_at_ms| u64::try_from(ends_at_ms.saturating_sub(now_ms)).ok())
            .filter(|left_ms| *left_ms > 0)
            .map(Duration::from_millis))
    }

    /// Durably pin a session just created on the chosen account's worker, where the pool
    /// has placed it. The guard is its active load.
    pub(crate) async fn pin_created(
        &self,
        session: &SessionRef,
        pending: PendingSessionReservation,
    ) -> Result<ReservationGuard, HarnessAccountsError> {
        let owner = self.request(None)?;
        Ok(self
            .accounts
            .controller()
            .pin_created_session(&owner.of_pool(), session, pending)
            .await?)
    }

    /// The account a session is pinned to, checked by the controller as one that may
    /// still serve it, with the load the session will hold. Like a create, it waits out
    /// the pause after a crash instead of being refused by it (D204).
    pub(crate) async fn acquire_pinned(
        &self,
        session: &SessionRef,
    ) -> Result<(AccountProfileId, ReservationGuard), HarnessAccountsError> {
        self.acquire(session, None).await
    }

    /// The load of a session on its account: the one its row names, or the one the caller
    /// already found.
    async fn acquire(
        &self,
        session: &SessionRef,
        known: Option<AccountProfileId>,
    ) -> Result<(AccountProfileId, ReservationGuard), HarnessAccountsError> {
        loop {
            let owner = self.request(None)?;
            let request = owner.of_pool();
            let controller = self.accounts.controller();
            let acquired = match known {
                None => {
                    controller
                        .acquire_pinned_session(&request, session, true)
                        .await
                }
                Some(profile) => controller
                    .acquire_session_on(&request, session, profile, true)
                    .await
                    .map(|load| (profile, load)),
            };
            let refusal = match acquired {
                Ok(acquired) => return Ok(acquired),
                Err(refusal) => refusal,
            };
            let pause = match &refusal {
                // A closed or signed-out account is refused for that first.
                ControllerError::Pinned(pinned)
                    if pinned.reason == ProfileIneligibilityReason::RuntimeUnhealthy =>
                {
                    self.crash_pause(pinned.profile_id)?
                }
                ControllerError::Pinned(_)
                | ControllerError::Selection(_)
                | ControllerError::Port(_)
                | ControllerError::Floor(_)
                | ControllerError::OutsideScope
                | ControllerError::Stale => None,
            };
            let Some(pause) = pause else {
                return Err(refusal.into());
            };
            self.clock.sleep_for(pause).await;
        }
    }

    /// Admit work for a session live on `id`'s worker at `epoch`. An administrator
    /// closing the account stops its live sessions too.
    pub(crate) async fn admit_dispatch(
        &self,
        session: &SessionRef,
        id: AccountProfileId,
        epoch: DoorEpoch,
        model: PinnedModelLimit<'static>,
    ) -> Result<(), HarnessAccountsError> {
        self.admit(session, (id, epoch), model, false).await
    }

    /// `known` says that the caller found the session's account itself, so its row, which may
    /// not exist, is not asked.
    async fn admit(
        &self,
        session: &SessionRef,
        (id, epoch): (AccountProfileId, DoorEpoch),
        model: PinnedModelLimit<'static>,
        known: bool,
    ) -> Result<(), HarnessAccountsError> {
        let limit_id = match model {
            PinnedModelLimit::Bucket(limit) => Some(limit),
            PinnedModelLimit::AnyBucket | PinnedModelLimit::WindowsOnly => None,
        };
        let owner = self.request(limit_id)?;
        let request = owner.of_pool();
        let controller = self.accounts.controller();
        let checked = if known {
            controller
                .check_live_turn_policy_on(&request, session, id, model)
                .await
                .map(|()| id)
        } else {
            controller
                .check_live_session_turn_policy(&request, session, model)
                .await
        };
        let pinned = checked.map_err(|error| selection_refusal(&request, error))?;
        if pinned != id {
            return Err(HarnessAccountsError::PinnedElsewhere { harness: H::KIND });
        }
        let status = controller
            .store()
            .load_profile(id)
            .await?
            .filter(|profile| profile.harness == H::KIND)
            .ok_or(HarnessAccountsError::PinnedElsewhere { harness: H::KIND })?
            .admin_status;
        match status {
            ProfileAdminStatus::Enabled | ProfileAdminStatus::Draining => {}
            ProfileAdminStatus::Disabled | ProfileAdminStatus::Retired => {
                return Err(HarnessAccountsError::AccountClosed {
                    harness: H::KIND,
                    status,
                });
            }
        }
        self.harness.check_live(session, id, epoch)
    }
}

fn refused(error: HarnessAccountsError) -> WorkerPoolError {
    WorkerPoolError::Accounts(error.to_string())
}

impl<H, R, K> ManagedAccounts for ManagedHarnessAccounts<H, R, K>
where
    H: ManagedHarness,
    R: AccountAdapterRegistry,
    K: AccountRouterHookPort,
{
    type Pending = PendingSessionReservation;
    type Guard = ReservationGuard;

    fn select_for_create<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, PendingSessionReservation)> {
        Box::pin(async move { self.select_for_create(model).await.map_err(refused) })
    }
    fn pin_created<'a>(
        &'a self,
        session: &'a SessionRef,
        pending: PendingSessionReservation,
    ) -> WorkerPoolFuture<'a, ReservationGuard> {
        Box::pin(async move {
            #[cfg(feature = "runtime-test-support")]
            if let Some(gate) = self.accounts.wait_for_unplaced_commands.get() {
                gate.notified().await;
            }
            self.pin_created(session, pending).await.map_err(refused)
        })
    }
    fn create_settled(&self, session: &SessionRef) {
        if let Some(notify) = self.accounts.creation_settled.get() {
            notify(session);
        }
    }
    fn acquire_pinned<'a>(
        &'a self,
        session: &'a SessionRef,
    ) -> WorkerPoolFuture<'a, (AccountProfileId, ReservationGuard)> {
        Box::pin(async move { self.acquire_pinned(session).await.map_err(refused) })
    }
    fn acquire_on<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
    ) -> WorkerPoolFuture<'a, ReservationGuard> {
        Box::pin(async move {
            let acquired = self.acquire(session, Some(profile)).await;
            acquired.map(|(_, load)| load).map_err(refused)
        })
    }
    fn admit_on<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        model: PinnedModelLimit<'static>,
    ) -> WorkerPoolFuture<'a, ()> {
        Box::pin(async move {
            self.admit(session, (profile, epoch), model, true)
                .await
                .map_err(refused)
        })
    }
    fn admit_dispatch<'a>(
        &'a self,
        session: &'a SessionRef,
        profile: AccountProfileId,
        epoch: DoorEpoch,
        model: PinnedModelLimit<'static>,
    ) -> WorkerPoolFuture<'a, ()> {
        Box::pin(async move {
            self.admit_dispatch(session, profile, epoch, model)
                .await
                .map_err(refused)
        })
    }
}

#[cfg(test)]
#[path = "harness_accounts_managed_test.rs"]
mod tests;
