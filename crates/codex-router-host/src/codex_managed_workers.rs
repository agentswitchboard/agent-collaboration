//! The Codex servers of the managed accounts, one `codex app-server` for each. The shared
//! pool decides which account a session is on; this starts, watches and stops the servers.
use crate::{
    ChildCommandSpec, ChildOutput, HarnessAccountsError, HarnessAccountsRuntime,
    codex_account_doors::{CodexDoors, RunCodexServer},
    codex_leftover_server::end_leftover_server,
    codex_server_process::CodexServerProcess,
    codex_server_schemas::CodexServerSchemas,
    codex_thread_loading::{RouterToolsOfThread, load_thread},
    codex_work_watch::CodexWorkWatch,
    harness_accounts_managed::ManagedHarnessAccounts,
    managed_login_change::ChangeLogin,
};
use codex_account_adapter::{
    CodexAdapterError, CodexLaunchSpec, LockedProfileHome, ProfileHomeSpec,
};
use codex_native_integration::{
    ExecutableIdentity, NativeConnectionError, NativeOperation, NativePayloadSchemas,
    NativeProtocolConnection, executable_identity,
};
use collaboration_protocol::{EndpointRef, SessionRef};
use collaboration_runtime::{
    CodexAccountServers, CodexBackendRefusal, CodexCatalogue, CodexGenerationSequence,
    NativeControlBackend, NativeGenerationGate,
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountProfileStorePort, DoorEpoch, PersonId,
    PinnedModelLimit,
};
use switchboard_account_controller::{
    CreateOnAccount, CreateTicket, ManagedWorkerPool, PendingSessionReservation, ReservationGuard,
    SpawnFuture, StartAttemptError, StartedWorker, WorkAnswer, WorkLease, WorkerDoor, WorkerGone,
    WorkerPoolError, WorkerSpawner, WorkerStopper,
};
use switchboard_account_profile_lock::ProfileLocks;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

/// How often a start looks whether its server answers.
const READY_LOOK: Duration = Duration::from_millis(50);

/// The running server of one account.
#[derive(Clone)]
pub(crate) struct CodexWorker {
    process: CodexServerProcess,
    pub(crate) backend: NativeControlBackend,
}

impl WorkerDoor for CodexWorker {
    /// Nothing is attached: every caller opens a connection of its own.
    type Attachments = ();
    fn is_live(&self) -> bool {
        !self.process.is_gone()
    }
    /// Only the server knows what it works on, also for a person in a terminal.
    fn busy_session(&self) -> Option<String> {
        None
    }
    fn ask_for_work(&self) -> WorkAnswer<'_> {
        Box::pin(async move {
            if self.process.is_gone() {
                return Ok(());
            }
            match first_thread_at_work(&self.backend).await {
                Ok(None) => Ok(()),
                Ok(at_work) => Err(at_work),
                // A server that does not answer may work. It is asked again.
                Err(_) => Err(None),
            }
        })
    }
    fn apply_attachments(&self, (): &()) {}
}

/// A loaded thread with a running turn, if any.
async fn first_thread_at_work(
    backend: &NativeControlBackend,
) -> Result<Option<String>, NativeConnectionError> {
    let unavailable = |_| NativeConnectionError::Unavailable;
    let admission = backend.gate.acquire().map_err(unavailable)?;
    let schemas = admission
        .schemas()
        .ok_or(NativeConnectionError::Unavailable)?;
    let mut server = NativeProtocolConnection::connect(admission.backend_path()).await?;
    let mut cursor = Value::Null;
    loop {
        let page = server
            .request_validated(
                &schemas,
                NativeOperation::ListLoadedThreads,
                json!({"cursor":cursor}),
            )
            .await?;
        let threads = page
            .get("data")
            .and_then(Value::as_array)
            .ok_or(NativeConnectionError::Protocol)?;
        for thread in threads.iter().filter_map(Value::as_str) {
            let read = server
                .request_validated(
                    &schemas,
                    NativeOperation::ReadThread,
                    json!({"threadId":thread,"includeTurns":false}),
                )
                .await;
            let status = match &read {
                Ok(read) => read.pointer("/thread/status/type").and_then(Value::as_str),
                // It was unloaded since the list was made.
                Err(NativeConnectionError::Rejected { .. }) => continue,
                Err(_) => return Err(NativeConnectionError::Unavailable),
            };
            // After a system error no turn runs. A state that is new to us may be work.
            if !matches!(status, Some("idle" | "notLoaded" | "systemError")) {
                return Ok(Some(thread.to_owned()));
            }
        }
        cursor = page.get("nextCursor").cloned().unwrap_or(Value::Null);
        if cursor.is_null() {
            return Ok(None);
        }
    }
}

type Pool = ManagedWorkerPool<CodexWorker, PendingSessionReservation, ReservationGuard>;
pub(crate) type CodexCreate =
    CreateOnAccount<CodexWorker, PendingSessionReservation, ReservationGuard>;
pub(crate) type CodexCreateTicket =
    CreateTicket<CodexWorker, PendingSessionReservation, ReservationGuard>;

/// What the servers of this Host share.
pub(crate) struct ManagedCodexInputs {
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) owner: PersonId,
    pub(crate) endpoint: EndpointRef,
    pub(crate) generations: CodexGenerationSequence,
    pub(crate) schemas: CodexServerSchemas,
    pub(crate) executable: PathBuf,
    pub(crate) clock: Arc<dyn RuntimeClock>,
}

pub(crate) struct ManagedCodexServers {
    inputs: ManagedCodexInputs,
    pub(crate) pool: Arc<Pool>,
    /// The servers' processes, and what waits for their end.
    tasks: TaskTracker,
    stopping: CancellationToken,
    /// Known once the sessions' credentials are.
    tools: OnceLock<Arc<dyn RouterToolsOfThread>>,
    me: Weak<Self>,
}

/// Why accounts could not be checked, in the call that asked for the checks. They run in the
/// task of that call, and two calls at the same time read only their own reasons.
#[derive(Clone, Default)]
struct StartFailures(Arc<Mutex<BTreeMap<AccountProfileId, String>>>);

tokio::task_local! {
    static START_FAILURES: StartFailures;
}

impl StartFailures {
    fn held(&self) -> MutexGuard<'_, BTreeMap<AccountProfileId, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do `work`, and answer what its checks found as well.
    async fn of<T>(work: impl Future<Output = T>) -> (T, BTreeMap<AccountProfileId, String>) {
        let failures = Self::default();
        let done = START_FAILURES.scope(failures.clone(), work).await;
        let found = std::mem::take(&mut *failures.held());
        (done, found)
    }

    /// A check outside such a call, as for the status page, has nobody to tell.
    fn note(profile: AccountProfileId, failure: Option<String>) {
        let _nobody_asked = START_FAILURES.try_with(|failures| match failure {
            Some(failure) => failures.held().insert(profile, failure),
            None => failures.held().remove(&profile),
        });
    }
}

/// The door of a start that is running. It fails unless the start is confirmed, also when
/// the start is dropped.
struct StartingDoor<'a> {
    doors: &'a CodexDoors,
    profile: AccountProfileId,
    epoch: DoorEpoch,
}
impl Drop for StartingDoor<'_> {
    fn drop(&mut self) {
        if let Ok(mut doors) = self.doors.owner() {
            // Refused once the door is ready.
            let _confirmed = doors.fail_door_start(self.profile, self.epoch);
        }
    }
}

type StartError = StartAttemptError<String>;

struct PreparedStart {
    locked: LockedProfileHome,
    executable: ExecutableIdentity,
    schemas: Arc<NativePayloadSchemas>,
}

fn refused(reason: impl std::fmt::Display) -> StartError {
    StartAttemptError::Refused(reason.to_string())
}
fn failed(reason: impl std::fmt::Display) -> StartError {
    StartAttemptError::Failed(reason.to_string())
}

/// A folder that could not be read or written for a moment may work the next time. Any other
/// answer is about the account, and stays the same.
fn account_error(error: &HarnessAccountsError) -> StartError {
    if matches!(
        error,
        HarnessAccountsError::Adapter(
            CodexAdapterError::DirectoryLockBusy | CodexAdapterError::Io(_)
        )
    ) {
        failed(error)
    } else {
        refused(error)
    }
}

impl ManagedCodexServers {
    pub(crate) fn new(inputs: ManagedCodexInputs) -> Arc<Self> {
        let accounts = Arc::new(ManagedHarnessAccounts::new(
            inputs.accounts.clone(),
            inputs.accounts.codex_doors.clone(),
            inputs.owner.clone(),
            inputs.clock.clone(),
        ));
        let pool = Arc::new(Pool::new(
            AccountHarnessKind::Codex,
            inputs.clock.clone(),
            accounts,
            inputs.accounts.codex_doors.fences(),
        ));
        let servers = Arc::new_cyclic(|me| Self {
            inputs,
            pool,
            tasks: TaskTracker::new(),
            stopping: CancellationToken::new(),
            tools: OnceLock::new(),
            me: me.clone(),
        });
        servers.inputs.accounts.codex_servers.install(&servers);
        servers
            .inputs
            .accounts
            .codex_login_changes
            .install(&servers);
        servers
    }

    /// The pool starts servers through this same value.
    pub(crate) fn spawner(&self) -> Result<Arc<dyn WorkerSpawner<CodexWorker>>, WorkerPoolError> {
        match self.me.upgrade() {
            Some(servers) => Ok(servers),
            None => Err(WorkerPoolError::ShuttingDown(AccountHarnessKind::Codex)),
        }
    }

    /// Give the threads of the accounts the Router's own tools from now on.
    pub(crate) fn offer_tools(&self, tools: Arc<dyn RouterToolsOfThread>) -> std::io::Result<()> {
        self.tools
            .set(tools)
            .map_err(|_| std::io::Error::other("duplicate tools for Codex accounts"))
    }

    /// The account's server with the thread loaded on it, for work on that thread.
    async fn with_thread_loaded(
        &self,
        backend: NativeControlBackend,
        session: &SessionRef,
    ) -> Result<NativeControlBackend, CodexBackendRefusal> {
        load_thread(&backend, session, self.tools.get().map(Arc::as_ref))
            .await
            .map_err(CodexBackendRefusal::Account)?;
        Ok(backend)
    }

    /// Choose the account of a new session. The choice needs every account's own server, so
    /// a refusal says which of them did not start, and why.
    pub(crate) async fn begin_create(
        &self,
        model: Option<&str>,
    ) -> Result<CodexCreate, WorkerPoolError> {
        let create = self.pool.begin_create(model, self.spawner()?);
        let (create, failures) = StartFailures::of(create).await;
        create.map_err(|refused| {
            if failures.is_empty() {
                return refused;
            }
            let failures: Vec<&str> = failures.values().map(String::as_str).collect();
            WorkerPoolError::Accounts(format!("{refused}. {}", failures.join(" ")))
        })
    }

    /// The created session is stored: it gets its place on the server it was created on.
    pub(crate) async fn settle_create(
        &self,
        ticket: CodexCreateTicket,
        session: &SessionRef,
    ) -> Result<(), WorkerPoolError> {
        ticket.settle_live(&self.on_this_machine(session)?).await
    }

    /// The session was closed or archived, and does not weigh on its account any more.
    pub(crate) fn close_session(&self, session: &SessionRef) {
        if let Ok(session) = self.on_this_machine(session) {
            self.pool.close_session(&session);
        }
    }

    /// The name a session has among the accounts.
    fn on_this_machine(
        &self,
        session: &SessionRef,
    ) -> Result<workspace_ids::SessionRef, WorkerPoolError> {
        let id = String::from(session.session_id.clone());
        Ok(workspace_ids::SessionRef {
            machine_id: self.inputs.accounts.pins.machine.clone(),
            session_id: id
                .parse()
                .map_err(|_| WorkerPoolError::Accounts("not a session of this Mac".to_owned()))?,
        })
    }

    /// Take no new work. Whoever waits for a server is told now.
    pub(crate) fn close(&self) {
        self.pool.close();
    }

    /// Stop every server, also one that is starting, and wait until none is left.
    pub(crate) async fn shutdown(&self) {
        self.stopping.cancel();
        self.pool.close();
        self.pool.finish_starts().await;
        self.tasks.close();
        self.tasks.wait().await;
    }

    /// What a start needs before its program can run. A sign-in or a stop ends it here.
    async fn prepare_start(&self, profile: AccountProfileId) -> Result<PreparedStart, StartError> {
        let ManagedCodexInputs {
            accounts,
            owner,
            clock,
            ..
        } = &self.inputs;
        let locked = accounts
            .prepare_codex_home(owner, profile)
            .await
            .map_err(|error| account_error(&error))?;
        if !locked.home.has_login() {
            return Err(refused(
                "this Codex account is not signed in. Sign in under Machines in Switchboard",
            ));
        }
        end_leftover_server(&locked.home.socket_path, clock.as_ref())
            .await
            .map_err(refused)?;
        let executable = executable_identity(&self.inputs.executable)
            .await
            .map_err(refused)?;
        let schemas = self.inputs.schemas.of(&executable).await.map_err(failed)?;
        Ok(PreparedStart {
            locked,
            executable,
            schemas,
        })
    }

    async fn start(
        &self,
        profile: AccountProfileId,
    ) -> Result<StartedWorker<CodexWorker>, StartError> {
        let ManagedCodexInputs {
            accounts, clock, ..
        } = &self.inputs;
        let PreparedStart {
            locked,
            executable,
            schemas,
        } = tokio::select! {
            biased;
            reason = self.pool.until_start_is_unwanted(profile) => return Err(refused(reason)),
            prepared = self.prepare_start(profile) => prepared?,
        };
        let home = locked.home.clone();
        let (socket, watched) = (home.socket_path.clone(), schemas.clone());
        let launch = accounts.begin_codex_start(&home).map_err(failed)?;
        let epoch = launch.door_epoch;
        let _unless_confirmed = StartingDoor {
            doors: &accounts.codex_doors,
            profile,
            epoch,
        };
        let command = ChildCommandSpec::new(executable.canonical_path().to_owned())
            .with_arguments(launch.arguments.clone())
            .with_complete_environment(launch.environment.clone())
            .with_output(ChildOutput::Telemetry);
        let process =
            CodexServerProcess::start(&command, clock.clone(), &self.tasks, self.stopping.clone())
                .map_err(refused)?;
        // The folder stays locked until the server answers on its socket, or is gone.
        match self.serve(&process, home, &launch, schemas).await {
            Ok(door) => {
                drop(locked);
                self.watch(&door, (profile, epoch), socket, watched);
                Ok(StartedWorker { door, epoch })
            }
            Err(error) => {
                // Whoever waits for this start may use the account's folder next.
                process.end();
                process.gone().await;
                Err(error)
            }
        }
    }

    /// Open the server's gate once it is ready.
    async fn serve(
        &self,
        process: &CodexServerProcess,
        home: ProfileHomeSpec,
        launch: &CodexLaunchSpec,
        schemas: Arc<NativePayloadSchemas>,
    ) -> Result<CodexWorker, StartError> {
        self.until_ready(process, &home).await?;
        let gate = NativeGenerationGate::for_account_server();
        let generation = self.inputs.generations.next_generation().map_err(refused)?;
        gate.activate(generation, home.socket_path, Some(schemas))
            .map_err(refused)?;
        self.inputs
            .accounts
            .confirm_codex_server_ready(home.profile_id, launch)
            .map_err(failed)?;
        Ok(CodexWorker {
            process: process.clone(),
            backend: NativeControlBackend {
                account: Some(home.profile_id.as_uuid()),
                endpoint: self.inputs.endpoint.clone(),
                gate,
                codex_home: home.root_dir,
            },
        })
    }

    /// Wait until the server answers. It may take as long as it runs (D204).
    async fn until_ready(
        &self,
        process: &CodexServerProcess,
        home: &ProfileHomeSpec,
    ) -> Result<(), StartError> {
        let answers = async {
            while NativeProtocolConnection::connect(&home.socket_path)
                .await
                .is_err()
            {
                self.inputs.clock.sleep_for(READY_LOOK).await;
            }
        };
        tokio::select! {
            biased;
            () = process.gone() => Err(failed("it ended before it was ready")),
            reason = self.pool.until_start_is_unwanted(home.profile_id) => Err(refused(reason)),
            () = answers => Ok(()),
        }
    }

    /// The work on a server is heard until its end. Planned or not, its connections end
    /// then, and the pool hears of it.
    fn watch(
        &self,
        door: &CodexWorker,
        (profile, epoch): (AccountProfileId, DoorEpoch),
        socket: PathBuf,
        schemas: Arc<NativePayloadSchemas>,
    ) {
        let (process, gate) = (door.process.clone(), door.backend.gate.clone());
        let servers = self.me.clone();
        let work = CodexWorkWatch {
            server_account: door.backend.account,
            accounts: self.inputs.accounts.clone(),
            profile,
            epoch,
            socket,
            schemas,
            clock: self.inputs.clock.clone(),
        };
        self.tasks.spawn(async move {
            work.run(&process).await;
            if let Err(error) = gate.retire() {
                tracing::warn!(%error, "an ended Codex server is still offered");
            }
            if let Some(servers) = servers.upgrade()
                && let Some((_, gone)) = servers.pool.on_worker_exited(profile, epoch)
            {
                gone.report();
            }
        });
    }

    fn report_when_gone(&self, door: CodexWorker, gone: WorkerGone) {
        self.tasks.spawn(async move {
            door.process.gone().await;
            gone.report();
        });
    }
}

impl WorkerSpawner<CodexWorker> for ManagedCodexServers {
    fn spawn_worker(&self, profile: AccountProfileId) -> SpawnFuture<'_, CodexWorker> {
        Box::pin(async move {
            self.start(profile)
                .await
                .map_err(|error| error.map_refusal(WorkerPoolError::Accounts))
        })
    }
    fn discard(&self, door: CodexWorker, gone: WorkerGone) {
        door.process.end();
        self.report_when_gone(door, gone);
    }
}

impl WorkerStopper<CodexWorker> for ManagedCodexServers {
    fn stop(&self, door: CodexWorker, gone: WorkerGone) {
        // Closed first: whoever is still connected begins no turn on a server that ends.
        if let Err(error) = door.backend.gate.close() {
            tracing::warn!(%error, "a Codex server that stops is still offered");
        }
        door.process.finish_turns();
        self.report_when_gone(door, gone);
    }
}

impl ChangeLogin for ManagedCodexServers {
    fn change_login<'a>(
        &'a self,
        profile: AccountProfileId,
        change: BoxFuture<'a, ()>,
    ) -> BoxFuture<'a, Result<(), WorkerPoolError>> {
        let waiting = |session: &str| {
            tracing::info!(session, "a Codex sign-in waits for running work");
        };
        Box::pin(self.pool.change_login(profile, self, waiting, change))
    }
}

/// Without its owner nobody could stop a server later.
impl Drop for ManagedCodexServers {
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

fn account_id(account: uuid::Uuid) -> Option<AccountProfileId> {
    account.to_string().try_into().ok()
}

impl CodexAccountServers for ManagedCodexServers {
    fn running(&self, account: uuid::Uuid) -> Result<NativeControlBackend, CodexBackendRefusal> {
        let profile = account_id(account).ok_or(CodexBackendRefusal::Unavailable)?;
        match self.pool.live_door_of(profile) {
            Some(door) => Ok(door.backend),
            None if self.pool.is_starting(profile) => Err(CodexBackendRefusal::Starting),
            None => Err(CodexBackendRefusal::NotRunning),
        }
    }
    fn running_with<'a>(
        &'a self,
        account: uuid::Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move {
            self.with_thread_loaded(self.running(account)?, session)
                .await
        })
    }
    fn start_for<'a>(
        &'a self,
        account: uuid::Uuid,
        session: &'a SessionRef,
    ) -> BoxFuture<'a, Result<NativeControlBackend, CodexBackendRefusal>> {
        Box::pin(async move {
            let profile = account_id(account).ok_or(CodexBackendRefusal::Unavailable)?;
            let refused = |error: WorkerPoolError| CodexBackendRefusal::Account(error.to_string());
            let place = self.on_this_machine(session).map_err(refused)?;
            // Codex names the limits of an account itself, and none of them by a model's name.
            let any = PinnedModelLimit::AnyBucket;
            let spawner = self.spawner().map_err(refused)?;
            let placed = self.pool.ensure_placed(&place, profile, spawner, any);
            let (placed, failures) = StartFailures::of(placed).await;
            let placed = placed.map_err(|error| match failures.get(&profile) {
                Some(failure) => CodexBackendRefusal::Account(format!("{error}. {failure}")),
                None => refused(error),
            })?;
            let backend = NativeControlBackend {
                gate: placed.door.backend.gate.for_work(placed.work),
                ..placed.door.backend
            };
            self.with_thread_loaded(backend, session).await
        })
    }
    fn catalogues(&self) -> BoxFuture<'_, std::io::Result<Vec<CodexCatalogue>>> {
        Box::pin(async move {
            let accounts = &self.inputs.accounts;
            let profiles = accounts
                .controller()
                .store()
                .list_profiles(AccountHarnessKind::Codex)
                .await
                .map_err(std::io::Error::other)?;
            Ok(profiles
                .into_iter()
                .filter(|profile| profile.owner_person_id == self.inputs.owner)
                .map(|profile| CodexCatalogue {
                    codex_home: accounts.homes.profile_folder(profile.profile_id),
                    account: Some(profile.profile_id.as_uuid()),
                    label: Some(profile.label.as_str().to_owned()),
                })
                .collect())
        })
    }
}

impl RunCodexServer for ManagedCodexServers {
    fn keep_running(
        &self,
        profile: AccountProfileId,
    ) -> BoxFuture<'_, Result<WorkLease, WorkerPoolError>> {
        Box::pin(async move {
            if self.pool.live_door_of(profile).is_none() {
                // It may take long to start. Another account can serve meanwhile.
                ProfileLocks::report_waiting();
            }
            let running = self.pool.running_worker(profile, self.spawner()?).await;
            match running {
                Ok((_, running)) => {
                    StartFailures::note(profile, None);
                    Ok(running)
                }
                Err(error) => {
                    if !matches!(
                        error,
                        WorkerPoolError::SigningIn(_) | WorkerPoolError::ShuttingDown(_)
                    ) {
                        StartFailures::note(profile, Some(error.to_string()));
                    }
                    Err(error)
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "codex_managed_workers_test.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "codex_managed_workers_start_test.rs"]
mod start_tests;
