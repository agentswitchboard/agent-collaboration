//! Antigravity sessions that name an account of the pool from before managed accounts.
//! They run through that pool, one instance per account. An account's program starts when
//! one of its sessions is opened, and an instance whose program ended is thrown away, so
//! the next open starts afresh.
use crate::external_provider_supervisor::{
    ConnectionShutdown, ProfileLaunch, SessionStore,
    account_doors::{ManagedDoors, unavailable},
    harness_connection::ApprovalInstaller,
};
use collaboration_protocol::{OperationId, SessionRef};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use switchboard_account_controller::{StartAttemptError, start_with_retries};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    DispatchLease, Door, DoorBuilder, DoorResult, EndpointAttachments, EndpointDoorPoolPort,
    LoadTicket,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

/// What T-0084 decided to say until there is a way to open a session without an account.
const WITHOUT_ACCOUNT: &str =
    "This session was made before Router accounts and cannot be continued yet.";

/// Opens one account of the older pool and starts its program.
pub(crate) type OlderAccountOpener = Arc<
    dyn Fn(
            Uuid,
        ) -> futures_util::future::BoxFuture<
            'static,
            Result<(crate::ExternalProviderRuntime, ProfileLaunch), StartAttemptError<String>>,
        > + Send
        + Sync,
>;

#[derive(Default)]
struct State {
    accounts: BTreeMap<Uuid, Arc<ManagedDoors>>,
    sessions: BTreeMap<String, Uuid>,
    attachments: EndpointAttachments,
}

pub(in crate::external_provider_supervisor) struct OlderAntigravitySessions {
    open: OlderAccountOpener,
    clock: Arc<dyn RuntimeClock>,
    approvals: ApprovalInstaller,
    store: Arc<dyn SessionStore>,
    state: Mutex<State>,
    /// One start at a time for each account.
    starting: Mutex<BTreeMap<Uuid, Arc<tokio::sync::Mutex<()>>>>,
    closed: CancellationToken,
    ended: TaskTracker,
    join_failed: Arc<AtomicBool>,
}

impl OlderAntigravitySessions {
    pub(super) fn new(
        open: OlderAccountOpener,
        clock: Arc<dyn RuntimeClock>,
        approvals: ApprovalInstaller,
        store: Arc<dyn SessionStore>,
        join_failed: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            open,
            clock,
            approvals,
            store,
            state: Mutex::default(),
            starting: Mutex::default(),
            closed: CancellationToken::new(),
            ended: TaskTracker::new(),
            join_failed,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn starting_of(&self, account: Uuid) -> Arc<tokio::sync::Mutex<()>> {
        let mut starting = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
        starting.entry(account).or_default().clone()
    }

    fn accounts(&self) -> Vec<Arc<ManagedDoors>> {
        self.state().accounts.values().cloned().collect()
    }

    /// The account a session is open on, while that account's program runs.
    fn account_of(&self, target: &SessionRef) -> Option<Arc<ManagedDoors>> {
        let state = self.state();
        let account = state
            .sessions
            .get(&String::from(target.session_id.clone()))?;
        state
            .accounts
            .get(account)
            .filter(|doors| !doors.live_doors().is_empty())
            .cloned()
    }

    pub(super) fn pool_account(&self, target: &SessionRef) -> Option<Uuid> {
        let id = String::from(target.session_id.clone());
        self.state().sessions.get(&id).copied()
    }

    pub(super) fn live(&self) -> Vec<Door> {
        let accounts = self.accounts();
        accounts
            .iter()
            .flat_map(|doors| doors.live_doors())
            .collect()
    }
    pub(super) fn door_for(&self, target: &SessionRef) -> Option<Door> {
        EndpointDoorPoolPort::for_session(self.account_of(target)?.as_ref(), target)
    }
    pub(super) fn install(&self, hooks: &EndpointAttachments) {
        let accounts = {
            let mut state = self.state();
            state.attachments.clone_from(hooks);
            state.accounts.values().cloned().collect::<Vec<_>>()
        };
        for doors in accounts {
            doors.install_attachment(|installed| installed.clone_from(hooks));
        }
    }
    pub(super) fn close_session(&self, target: &SessionRef) -> bool {
        let id = String::from(target.session_id.clone());
        self.state().sessions.remove(&id).is_some()
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(super) async fn dispatch(
        &self,
        builder: DoorBuilder,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<Option<DispatchLease>> {
        let doors = self.account_of(target).ok_or_else(|| {
            unavailable(
                &"This older Antigravity session is not open. Open it again.",
                operation,
                target,
            )
        })?;
        doors.dispatch(builder, target, operation).await
    }

    #[expect(
        clippy::result_large_err,
        reason = "The typed failure retains the full published operation payload."
    )]
    pub(super) async fn load(
        &self,
        builder: DoorBuilder,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<(Option<DispatchLease>, Option<LoadTicket>)> {
        let refusal = |reason: &dyn std::fmt::Display| unavailable(reason, operation, target);
        let account = self
            .store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(|error| refusal(&error))?
            .and_then(|record| record.antigravity_account_id)
            .ok_or_else(|| refusal(&WITHOUT_ACCOUNT))?;
        let doors = self
            .running(account, &builder)
            .await
            .map_err(|reason| refusal(&reason))?;
        self.state()
            .sessions
            .insert(String::from(target.session_id.clone()), account);
        doors.load(builder, target, operation).await
    }

    /// The account's own instance of the older pool, with its program running.
    async fn running(
        &self,
        account: Uuid,
        builder: &DoorBuilder,
    ) -> Result<Arc<ManagedDoors>, String> {
        let turn = self.starting_of(account);
        let _one_start = turn.lock().await;
        let stopped = || "The Antigravity endpoint has stopped.".to_owned();
        if self.closed.is_cancelled() {
            return Err(stopped());
        }
        let ended = {
            let mut state = self.state();
            match state.accounts.get(&account) {
                Some(doors) if !doors.live_doors().is_empty() => return Ok(doors.clone()),
                Some(_) => state.accounts.remove(&account),
                None => None,
            }
        };
        if let Some(doors) = ended {
            self.finish(doors).await;
        }
        let (runtime, profile) = start_with_retries(
            || (self.open)(account),
            |delay| async move {
                tokio::select! {
                    biased;
                    () = self.closed.cancelled() => Err(stopped()),
                    () = self.clock.sleep_for(delay) => Ok(()),
                }
            },
        )
        .await
        .map_err(|error| match error {
            StartAttemptError::Refused(reason) => reason,
            StartAttemptError::Failed(reason) => format!(
                "Antigravity could not start for this older session: {reason}. Check the Antigravity program and its account, then open the session again."
            ),
        })?;
        let mut binding = runtime.into_binding(builder.identity.clone());
        binding.profile = Some(profile.clone());
        let door = builder.build(binding.into_controller(self.approvals.clone(), None));
        let doors = Arc::new(ManagedDoors::older_pool(
            door,
            &profile,
            self.approvals.clone(),
            self.store.clone(),
        )?);
        {
            let mut state = self.state();
            if !self.closed.is_cancelled() {
                doors.install_attachment(|installed| installed.clone_from(&state.attachments));
                state.accounts.insert(account, doors.clone());
                return Ok(doors);
            }
        }
        self.finish(doors).await;
        Err(stopped())
    }

    async fn finish(&self, doors: Arc<ManagedDoors>) {
        if matches!(
            doors.finish_agent_work().await,
            ConnectionShutdown::OwnerFailedToJoin
        ) {
            self.join_failed.store(true, Ordering::Release);
        }
        // Its last records are still written while a new program may already run.
        let never = CancellationToken::new();
        self.ended
            .spawn(async move { doors.finish_saves(&never).await });
    }

    pub(super) async fn shutdown(&self) {
        self.closed.cancel();
        // A start that is running hands its account back before its turn ends.
        let starting: Vec<_> = self
            .starting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for turn in starting {
            let _ended = turn.lock().await;
        }
        for doors in self.accounts() {
            if matches!(
                doors.finish_agent_work().await,
                ConnectionShutdown::OwnerFailedToJoin
            ) {
                self.join_failed.store(true, Ordering::Release);
            }
        }
        self.ended.close();
    }

    pub(super) async fn finish_saves(&self, stop_now: &CancellationToken) {
        for doors in self.accounts() {
            doors.finish_saves(stop_now).await;
        }
        tokio::select! {
            biased;
            () = self.ended.wait() => {}
            () = stop_now.cancelled() => {}
        }
    }
}
