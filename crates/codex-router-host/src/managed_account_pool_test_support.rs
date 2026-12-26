//! The real worker pool, controller and account doors with a stand-in program, for tests
//! that prove which account a session gets and when it may be served there.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{HarnessAccountsRuntime, harness_accounts_managed::ManagedHarnessAccounts};
use antigravity_account_adapter::AntigravityLaunchSpec;
use claude_account_adapter::ClaudeLaunchSpec;
use router_clock::RuntimeClock;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountRouterHookPort, DoorEpoch, PersonId,
    PinnedModelLimit,
};
use switchboard_account_controller::{
    AccountAdapterRegistry, ManagedAccounts, ManagedWorkerPool, PendingSessionReservation,
    ReservationGuard, SpawnFuture, StartAttemptError, StartedWorker, WorkLease, WorkerDoor,
    WorkerGone, WorkerPoolError, WorkerSpawner,
};
use workspace_ids::SessionRef;

pub enum LaunchForTest {
    Claude(ClaudeLaunchSpec),
    Antigravity(AntigravityLaunchSpec),
}

impl LaunchForTest {
    pub fn claude(&self) -> Option<&ClaudeLaunchSpec> {
        match self {
            Self::Claude(spec) => Some(spec),
            Self::Antigravity(_) => None,
        }
    }
    pub fn antigravity(&self) -> Option<&AntigravityLaunchSpec> {
        match self {
            Self::Antigravity(spec) => Some(spec),
            Self::Claude(_) => None,
        }
    }
    pub fn epoch(&self) -> DoorEpoch {
        match self {
            Self::Claude(spec) => spec.epoch,
            Self::Antigravity(spec) => spec.epoch,
        }
    }
}

/// A program that runs until the test ends it. The launch is the account's real one.
#[derive(Clone)]
pub struct ProgramForTest {
    pub profile: AccountProfileId,
    pub launch: Arc<LaunchForTest>,
    live: Arc<AtomicBool>,
}

impl WorkerDoor for ProgramForTest {
    type Attachments = ();
    fn is_live(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }
    fn busy_session(&self) -> Option<String> {
        None
    }
    fn apply_attachments(&self, (): &()) {}
}

struct Programs<R, K> {
    accounts: Arc<HarnessAccountsRuntime<R, K>>,
    harness: AccountHarnessKind,
    owner: PersonId,
}

impl<R: AccountAdapterRegistry + 'static, K: AccountRouterHookPort + 'static> Programs<R, K> {
    async fn launch(&self, profile: AccountProfileId) -> Result<LaunchForTest, String> {
        let accounts = &self.accounts;
        if self.harness == AccountHarnessKind::Claude {
            let spec = accounts
                .prepare_claude_worker_launch(&self.owner, profile)
                .await
                .map_err(|error| error.to_string())?;
            accounts
                .confirm_claude_worker_ready(&spec)
                .map_err(|error| error.to_string())?;
            Ok(LaunchForTest::Claude(spec))
        } else {
            let spec = accounts
                .prepare_antigravity_worker_launch(&self.owner, profile)
                .await
                .map_err(|error| error.to_string())?;
            accounts
                .confirm_antigravity_worker_ready(&spec)
                .map_err(|error| error.to_string())?;
            Ok(LaunchForTest::Antigravity(spec))
        }
    }
}

impl<R: AccountAdapterRegistry + 'static, K: AccountRouterHookPort + 'static>
    WorkerSpawner<ProgramForTest> for Programs<R, K>
{
    fn spawn_worker(&self, profile: AccountProfileId) -> SpawnFuture<'_, ProgramForTest> {
        Box::pin(async move {
            let launch = self
                .launch(profile)
                .await
                .map_err(|error| StartAttemptError::Refused(WorkerPoolError::Accounts(error)))?;
            Ok(StartedWorker {
                epoch: launch.epoch(),
                door: ProgramForTest {
                    profile,
                    launch: Arc::new(launch),
                    live: Arc::new(AtomicBool::new(true)),
                },
            })
        })
    }
    fn discard(&self, door: ProgramForTest, gone: WorkerGone) {
        door.live.store(false, Ordering::Release);
        gone.report();
    }
}

type Pool = ManagedWorkerPool<ProgramForTest, PendingSessionReservation, ReservationGuard>;

/// One owner's accounts of one harness, as their endpoint holds them.
pub struct AccountPoolForTest {
    pool: Arc<Pool>,
    programs: Arc<dyn WorkerSpawner<ProgramForTest>>,
}

impl AccountPoolForTest {
    /// Claude's pool, or Antigravity's for any other harness.
    pub fn new<R: AccountAdapterRegistry + 'static, K: AccountRouterHookPort + 'static>(
        accounts: &Arc<HarnessAccountsRuntime<R, K>>,
        harness: AccountHarnessKind,
        owner: &PersonId,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        let runtime = accounts.clone();
        let person = owner.clone();
        type Calls =
            Arc<dyn ManagedAccounts<Pending = PendingSessionReservation, Guard = ReservationGuard>>;
        let (harness, calls, fences): (_, Calls, _) = if harness == AccountHarnessKind::Claude {
            let doors = accounts.claude.clone();
            let fences = doors.fences();
            let calls = ManagedHarnessAccounts::new(runtime, doors, person, clock.clone());
            (harness, Arc::new(calls), fences)
        } else {
            let doors = accounts.antigravity.clone();
            let fences = doors.fences();
            let calls = ManagedHarnessAccounts::new(runtime, doors, person, clock.clone());
            (AccountHarnessKind::Antigravity, Arc::new(calls), fences)
        };
        Self {
            pool: Arc::new(ManagedWorkerPool::new(harness, clock, calls, fences)),
            programs: Arc::new(Programs {
                accounts: accounts.clone(),
                harness,
                owner: owner.clone(),
            }),
        }
    }

    /// A create that the agent answered with `session`.
    pub async fn create(&self, session: &SessionRef) -> Result<ProgramForTest, WorkerPoolError> {
        let chosen = self.pool.begin_create(None, self.programs.clone()).await?;
        let (program, ticket) = chosen.on_worker().await?;
        ticket.settle(session).await?;
        Ok(program)
    }

    /// Load a saved session onto its account, and answer the program it runs on.
    pub async fn load(&self, session: &SessionRef) -> Result<ProgramForTest, WorkerPoolError> {
        let load = self.pool.begin_load(session, self.programs.clone()).await?;
        if let Some(ticket) = load {
            ticket.confirm()?;
        }
        self.program_of(session)
            .ok_or_else(|| WorkerPoolError::Accounts("the session has no program".to_owned()))
    }

    pub fn program_of(&self, session: &SessionRef) -> Option<ProgramForTest> {
        self.pool.door_for(session)
    }

    pub async fn admit(&self, session: &SessionRef) -> Result<WorkLease, WorkerPoolError> {
        self.pool
            .admit_dispatch(session, PinnedModelLimit::AnyBucket)
            .await
    }

    /// The program ends by itself.
    pub fn program_exits(&self, program: &ProgramForTest) {
        program.live.store(false, Ordering::Release);
        self.pool
            .on_worker_exited(program.profile, program.launch.epoch());
    }
}
