//! The accounts' own Codex servers: real processes, the real pool, controller, account store
//! and doors. Only the program is a stand-in, which a test controls.
use super::*;
use crate::{
    HarnessDefaultHomes, HostAccountAdapterRegistry, ProviderSessionAccountPinStore,
    codex_stand_in_test_support::{Event, StandInCodex, StandInServer, drive, foreign_names},
};
use codex_account_adapter::RuntimeState;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use futures_util::FutureExt as _;
use router_clock::ManualClock;
use std::os::unix::fs::OpenOptionsExt as _;
use switchboard_account_contracts::{
    AccountProfile, CreditUsagePolicy, HarnessAuthMethod, ProfileAdminStatus,
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderSessionRecord;
use workspace_ids::SessionRef;

pub(crate) fn id(seed: u8) -> AccountProfileId {
    AccountProfileId::new_v7(1, [seed; 10])
}

/// The Router's tools, for a session that this Router created.
struct OneTool;
impl RouterToolsOfThread for OneTool {
    fn servers<'a>(
        &'a self,
        session: &'a collaboration_protocol::SessionRef,
    ) -> BoxFuture<'a, std::io::Result<serde_json::Map<String, Value>>> {
        let of = String::from(session.session_id.clone());
        let tools = json!({"router-session":{"command":"bridge","args":[of],"env":{}}});
        Box::pin(async move { Ok(tools.as_object().cloned().unwrap()) })
    }
}

/// Accounts of one owner with their real pool, controller, stores and doors.
pub(crate) struct Rig {
    _root: tempfile::TempDir,
    pub(crate) codex: StandInCodex,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) store: Arc<tokio::sync::Mutex<ProviderOperationStore>>,
    pub(crate) accounts: Arc<HarnessAccountsRuntime>,
    pub(crate) servers: Arc<ManagedCodexServers>,
    pub(crate) owner: PersonId,
}

impl Rig {
    /// Accounts of one owner, all signed in.
    pub(crate) async fn with_accounts(seeds: &[u8]) -> Self {
        Self::signed_in_with(HarnessAuthMethod::OAuth, seeds).await
    }

    pub(crate) async fn signed_in_with(method: HarnessAuthMethod, seeds: &[u8]) -> Self {
        Self::running(None, method, seeds).await
    }

    /// `installed` is a real Codex to run instead of the stand-in.
    async fn running(installed: Option<PathBuf>, method: HarnessAuthMethod, seeds: &[u8]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("r");
        switchboard_credential_custody::ensure_private_directory(&root).unwrap();
        let clock = Arc::new(ManualClock::new("2026-12-26T12:00:00Z".parse().unwrap()));
        let database = root.join("provider.sqlite");
        let store = ProviderOperationStore::open(&database);
        let store = Arc::new(tokio::sync::Mutex::new(store.await.unwrap()));
        let owner: PersonId = String::from(id(2)).parse().unwrap();
        let homes = HarnessDefaultHomes {
            codex: dir.path().join("codex"),
            claude: dir.path().join(".claude"),
            gemini: dir.path().join(".gemini"),
            router: None,
        };
        let codex = StandInCodex::install(&homes.codex, &dir.path().join("c.sock"));
        let service: collaboration_protocol::UuidIdentity = String::from(id(1)).try_into().unwrap();
        let accounts = HarnessAccountsRuntime::compose(
            &root,
            &homes,
            clock.clone(),
            ProviderSessionAccountPinStore::new(
                store.clone(),
                service.clone(),
                String::from(id(1)).parse().unwrap(),
            ),
            crate::harness_accounts_composition::Hooks::default(),
            HostAccountAdapterRegistry::new,
        );
        let accounts = Arc::new(accounts.await.unwrap());
        let servers = ManagedCodexServers::new(ManagedCodexInputs {
            accounts: accounts.clone(),
            owner: owner.clone(),
            endpoint: EndpointRef {
                service_id: service.clone(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            generations: CodexGenerationSequence::new(service),
            schemas: CodexServerSchemas::new(root.join("native-schema-managed"), None),
            executable: installed.unwrap_or_else(|| codex.executable.clone()),
            clock: clock.clone(),
        });
        servers.offer_tools(Arc::new(OneTool)).unwrap();
        let rig = Self {
            _root: dir,
            codex,
            clock,
            store,
            accounts,
            servers,
            owner,
        };
        for seed in seeds {
            rig.account(*seed, method).await;
            rig.sign_in(*seed, method).await;
        }
        rig
    }

    pub(super) async fn account(&self, seed: u8, auth_method: HarnessAuthMethod) {
        let profile = AccountProfile {
            profile_id: id(seed),
            label: format!("account-{seed}").try_into().unwrap(),
            harness: AccountHarnessKind::Codex,
            owner_person_id: self.owner.clone(),
            auth_method,
            local_principal_digest: None,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: i64::from(seed),
            updated_at_ms: i64::from(seed),
            principal_slot_id: Some(switchboard_account_contracts::PrincipalSlotId::new_v7(
                1, [seed; 10],
            )),
        };
        let accounts = self.accounts.controller().store();
        accounts.save_profile(&profile).await.unwrap();
    }

    async fn sign_in(&self, seed: u8, method: HarnessAuthMethod) {
        use std::io::Write as _;
        let home = self.accounts.prepare_codex_home(&self.owner, id(seed));
        let mut login = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(home.await.unwrap().home.root_dir.join("auth.json"))
            .unwrap();
        if method == HarnessAuthMethod::ApiKey {
            login
                .write_all(br#"{"OPENAI_API_KEY":"an-old-key"}"#)
                .unwrap();
        }
    }

    /// A create goes on by itself, as it does in the Host.
    fn create(&self) -> tokio::task::JoinHandle<Result<CodexCreate, WorkerPoolError>> {
        let servers = self.servers.clone();
        tokio::spawn(async move { servers.begin_create(None).await })
    }

    async fn session(&self, name: &str) -> SessionRef {
        self.stored_session(name, None).await;
        SessionRef {
            machine_id: String::from(id(1)).parse().unwrap(),
            session_id: name.parse().unwrap(),
        }
    }

    /// A saved session, with the account that its row names.
    pub(crate) async fn stored_session(
        &self,
        name: &str,
        account: Option<u8>,
    ) -> collaboration_protocol::SessionRef {
        let human = ProviderIdentity::try_human("human".into()).unwrap();
        let record = ProviderSessionRecord {
            account_profile_id: account.map(|seed| id(seed).as_uuid().try_into().unwrap()),
            desired_state: Default::default(),
            target: collaboration_protocol::SessionRef {
                endpoint: self.servers.inputs.endpoint.clone(),
                session_id: name.to_owned().try_into().unwrap(),
            },
            antigravity_account_id: None,
            working_directory: "/fixture".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: human.clone(),
            approver: human,
            updated_at_ms: 100,
            resume: Default::default(),
        };
        let mut store = self.store.lock().await;
        store.record_session(&record).await.unwrap();
        record.target
    }

    pub(super) fn no_other_server_was_started(&self) -> bool {
        self.codex.next_server().now_or_never().is_none()
    }

    /// The start of this server looks again, now that it answers.
    pub(crate) async fn finish<T>(&self, work: impl Future<Output = T>) -> T {
        drive(&self.clock, READY_LOOK, work).await
    }
}

fn account_of(server: &StandInServer) -> AccountProfileId {
    let folder = server.started.codex_home.file_name().unwrap();
    [3, 4]
        .map(id)
        .into_iter()
        .find(|id| folder.to_str() == Some(String::from(*id).as_str()))
        .unwrap()
}

/// Both accounts are asked at once: each has its server before either answers.
#[tokio::test]
async fn a_create_checks_every_account_at_once_on_its_own_server() {
    let rig = Rig::with_accounts(&[3, 4]).await;
    let create = rig.create();
    let mut first = rig.codex.next_server().await;
    let mut second = rig.codex.next_server().await;
    assert_ne!(account_of(&first), account_of(&second));
    assert_ne!(first.started.socket, second.started.socket);
    first.listen().await;
    second.listen().await;
    let create = rig.finish(create).await.unwrap().unwrap();
    let chosen = create.profile();
    let (worker, ticket) = create.on_worker().await.unwrap();
    let session = rig.session("one").await;
    ticket.settle_live(&session).await.unwrap();
    let serves = rig.servers.pool.door_for(&session).unwrap();
    assert_eq!(serves.backend.codex_home, worker.backend.codex_home);
    let folder = String::from(chosen);
    assert!(serves.backend.codex_home.ends_with(&folder));
    let on = serves.backend.gate.acquire().unwrap();
    let chosen_server = if account_of(&first) == chosen {
        &first
    } else {
        &second
    };
    assert_eq!(on.backend_path(), chosen_server.started.socket);
    assert!(rig.no_other_server_was_started());
    rig.servers.shutdown().await;
}

/// It never answers. Nobody but its own sessions may notice.
#[tokio::test]
async fn an_account_whose_server_never_answers_does_not_hold_up_a_create() {
    let rig = Rig::with_accounts(&[3, 4]).await;
    let create = rig.create();
    let silent = rig.codex.next_server().await;
    let mut other = rig.codex.next_server().await;
    other.listen().await;
    let create = rig.finish(create).await.unwrap().unwrap();
    assert_eq!(create.profile(), account_of(&other));
    let silent_account = account_of(&silent);
    let door = rig.accounts.codex_door_state(silent_account).unwrap();
    assert!(
        matches!(door, Some(RuntimeState::Starting { .. })),
        "its start goes on"
    );
    rig.servers.shutdown().await;
    assert!(silent.rest().await.contains(&Event::ToldToStop));
}

#[tokio::test]
async fn a_signed_out_account_gets_no_server() {
    let rig = Rig::with_accounts(&[3]).await;
    rig.account(4, HarnessAuthMethod::OAuth).await;
    let create = rig.create();
    let mut server = rig.codex.next_server().await;
    server.listen().await;
    let create = rig.finish(create).await.unwrap().unwrap();
    assert_eq!(create.profile(), id(3));
    assert_eq!(rig.accounts.codex_door_state(id(4)).unwrap(), None);
    assert!(rig.no_other_server_was_started());
    rig.servers.shutdown().await;
}

/// A day is no failure (D204): the create waits, and gets the one server that was started.
#[tokio::test]
async fn a_create_waits_for_a_server_that_needs_a_day_to_start() {
    let rig = Rig::with_accounts(&[3]).await;
    let create = rig.create();
    let mut server = rig.codex.next_server().await;
    let look = rig.clock.monotonic_now() + READY_LOOK;
    rig.clock.not_due_check_now(look).await;
    rig.clock.advance(Duration::from_secs(86_400)).unwrap();
    let look = rig.clock.monotonic_now() + READY_LOOK;
    rig.clock.not_due_check_now(look).await;
    assert!(!create.is_finished());
    server.listen().await;
    let create = rig.finish(create).await.unwrap().unwrap();
    assert_eq!(create.profile(), id(3));
    assert!(rig.no_other_server_was_started());
    rig.servers.shutdown().await;
}

/// D205: five starts with growing pauses, then whoever waits reads why.
#[tokio::test]
async fn a_server_that_crashes_five_times_refuses_the_create_with_its_reason() {
    let rig = Rig::with_accounts(&[3]).await;
    let create = rig.create();
    for pause in [1, 2, 4, 8].map(Duration::from_secs) {
        eprintln!("before a pause of {pause:?}");
        rig.codex.next_server().await.exit().await;
        let next_start = rig.clock.monotonic_now() + pause;
        rig.clock.not_due_check_now(next_start).await;
        rig.clock.advance(pause).unwrap();
    }
    rig.codex.next_server().await.exit().await;
    let refused = create.await.unwrap().err().unwrap().to_string();
    assert!(refused.contains("ended before it was ready"), "{refused}");
    assert!(rig.no_other_server_was_started());
    // The next create tries again at once, and after it works nothing is held against it.
    let create = rig.create();
    let mut server = drive(&rig.clock, Duration::from_secs(1), rig.codex.next_server()).await;
    server.listen().await;
    rig.finish(create).await.unwrap().unwrap();
    rig.servers.shutdown().await;
}

/// Codex says `systemError` of a thread that failed. It never ends, and it is no work.
#[tokio::test]
async fn a_broken_thread_does_not_hold_up_a_sign_in_and_a_working_one_does() {
    let rig = Rig::with_accounts(&[3]).await;
    let servers = rig.servers.clone();
    let start = tokio::spawn(async move { servers.keep_running(id(3)).await.map(drop) });
    let mut server = rig.codex.next_server().await;
    server.listen().await;
    rig.finish(start).await.unwrap().unwrap();
    let door = rig.servers.pool.live_door_of(id(3)).unwrap();
    server.broken_thread("failed").await;
    assert_eq!(door.ask_for_work().await, Ok(()));
    server.thread("working", true).await;
    assert_eq!(door.ask_for_work().await, Err(Some("working".to_owned())));
    server.thread("working", false).await;
    rig.servers.shutdown().await;
}

/// The runtime can be replaced while a server is starting. None is left behind.
#[tokio::test]
async fn a_stop_during_a_start_leaves_no_server() {
    let rig = Rig::with_accounts(&[3]).await;
    let create = rig.create();
    let server = rig.codex.next_server().await;
    rig.servers.shutdown().await;
    assert!(server.rest().await.contains(&Event::ToldToStop));
    assert!(create.await.unwrap().is_err());
    let door = rig.accounts.codex_door_state(id(3)).unwrap();
    assert!(!matches!(door, Some(RuntimeState::Ready { .. })));
}

/// Its session needs its account's next server; the other account does not notice.
#[tokio::test]
async fn a_server_that_ends_is_started_again_for_its_own_sessions_only() {
    let rig = Rig::with_accounts(&[3, 4]).await;
    let create = rig.create();
    let mut servers = [rig.codex.next_server().await, rig.codex.next_server().await];
    for server in &mut servers {
        server.listen().await;
    }
    let create = rig.finish(create).await.unwrap().unwrap();
    let account = create.profile();
    let (first, ticket) = create.on_worker().await.unwrap();
    let first = first.backend.gate.acquire().unwrap();
    let stored = rig.stored_session("one", None).await;
    let session = rig.servers.on_this_machine(&stored).unwrap();
    ticket.settle_live(&session).await.unwrap();
    let [one, two] = servers;
    let (its_own, other) = if account_of(&one) == account {
        (one, two)
    } else {
        (two, one)
    };
    its_own.exit().await;
    first.retirement().cancelled().await;
    assert!(rig.servers.pool.door_for(&session).is_none());
    assert!(rig.servers.pool.live_door_of(account_of(&other)).is_some());

    let (servers, work) = (rig.servers.clone(), stored.clone());
    let work = tokio::spawn(async move { servers.start_for(account.as_uuid(), &work).await });
    let next = rig.codex.next_server();
    let mut next = drive(&rig.clock, Duration::from_secs(1), next).await;
    assert_eq!(account_of(&next), account);
    next.listen().await;
    let backend = rig.finish(work).await.unwrap().unwrap();
    let on = backend.gate.acquire().unwrap();
    assert_eq!(on.backend_path(), next.started.socket);
    // The new server had no thread. It got this one with the session's own tools, once.
    let loaded = next.asked("thread/resume").await;
    assert_eq!(loaded["threadId"], "one");
    let its_tool = &loaded["config"]["mcp_servers"]["router-session"];
    assert_eq!(its_tool["args"], json!(["one"]));
    let again = rig.servers.start_for(account.as_uuid(), &stored).await;
    again.unwrap();
    next.next_thread("done").await;
    assert_eq!(next.asked_so_far("thread/resume"), 1);
    rig.servers.shutdown().await;
}

/// The Host's own keys must not replace the account's login.
#[tokio::test]
async fn a_server_gets_none_of_the_hosts_logins() {
    const IN_CHILD: &str = "CODEX_WORKER_ENVIRONMENT_CHILD";
    if std::env::var_os(IN_CHILD).is_none() {
        let selector = concat!(module_path!(), "::a_server_gets_none_of_the_hosts_logins");
        let selector = selector.split_once("::").unwrap().1;
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", selector, "--nocapture"])
            .env(IN_CHILD, "1")
            .envs(foreign_names().map(|name| (name, "canary")))
            .output()
            .await
            .unwrap();
        let printed = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{printed}");
        assert!(printed.contains("no login of the Host"), "{printed}");
        return;
    }
    assert!(foreign_names().all(|name| std::env::var_os(name).is_some()));
    let rig = Rig::with_accounts(&[3]).await;
    let create = rig.create();
    let server = rig.codex.next_server().await;
    assert_eq!(server.started.foreign_logins, [""; 0]);
    println!("no login of the Host");
    rig.servers.shutdown().await;
    drop(create.await);
}

/// The installed Codex on the same path: its own launch arguments, schemas, socket, answers
/// and stop. No login, no turn, and nothing of the owner's: it gets an empty home and none
/// of the variables that a session of an agent has.
#[tokio::test]
#[ignore = "requires installed codex binary on PATH; run with --run-ignored only"]
async fn the_installed_codex_runs_as_an_accounts_server_and_stops_on_one_signal() {
    const INSTALLED: &str = "INSTALLED_CODEX_UNDER_TEST";
    const SELECTOR: &str =
        "::the_installed_codex_runs_as_an_accounts_server_and_stops_on_one_signal";
    let Some(installed) = std::env::var_os(INSTALLED) else {
        let path = std::env::var_os("PATH").unwrap();
        let installed = std::env::split_paths(&path)
            .map(|folder| folder.join("codex"))
            .find_map(|codex| codex.canonicalize().ok())
            .expect("an installed codex");
        let home = tempfile::tempdir().unwrap();
        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--nocapture", "--exact"])
            .arg(format!(
                "{}{SELECTOR}",
                module_path!().split_once("::").unwrap().1
            ))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home.path())
            .env("TMPDIR", std::env::temp_dir())
            .env(INSTALLED, installed)
            .output()
            .await
            .unwrap();
        let printed = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{printed}{errors}");
        assert!(printed.contains("the installed Codex stopped"), "{printed}");
        return;
    };
    let rig = Rig::running(Some(installed.into()), HarnessAuthMethod::OAuth, &[3]).await;
    let servers = rig.servers.clone();
    let start = tokio::spawn(async move { servers.keep_running(id(3)).await });
    drop(rig.finish(start).await.unwrap().unwrap());
    let door = rig.servers.pool.live_door_of(id(3)).unwrap();
    // Its message schemas fit what we ask it.
    assert_eq!(first_thread_at_work(&door.backend).await.unwrap(), None);
    let servers = rig.servers.clone();
    let stopped = tokio::spawn(async move {
        let change = Box::pin(async { println!("nothing of it runs now") });
        servers.change_login(id(3), change).await
    });
    stopped.await.unwrap().unwrap();
    assert!(door.process.is_gone());
    rig.servers.shutdown().await;
    println!("the installed Codex stopped");
}
