//! Exercises the binding feed over both durable stores and the injected retry clock.

use super::{
    Arc, Binding, BindingSubscription, CancellationToken, Event, FeedRefusal, MACHINE, ORG,
    PublishOutcome, SessionBindingHub, StoredSessionReadDirectory, table,
};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use hegel::generators as gs;
use router_clock::{ManualClock, RuntimeClock};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_machine_core_store::{DaemonPeerGenerationStore, MACHINE_LOCAL_DATABASE};
use switchboard_session_registration::LiveSessions;
use switchboard_session_store::{ProviderOperationStore, ReadScopeNotifier};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use tempfile::TempDir;
use tokio::{process::Command, sync::Mutex, task::JoinSet};

#[path = "session_refresh_test.rs"]
mod refresh;

#[path = "session_follow_test.rs"]
mod follow;

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const ENROLLMENT: &str = "019abcde-f001-7a23-8b45-6789abcdef23";
const WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef24";
const CENTRAL_SESSION: &str = "019abcde-f001-7a23-8b45-6789abcdef25";
const ENDPOINT: &str = "claude-local";
const SESSION: &str = "registered-session";
const SEED: u64 = 0x517b;
const RETRY_DELAYS_SECS: [u64; 7] = [1, 2, 4, 8, 16, 30, 30];

#[derive(Clone, Copy)]
enum Reached {
    ScopeFlip,
    ScopeInstall,
    Registration,
    CredentialAdd,
    CredentialBump,
    CredentialWithdraw,
    Retry,
    CappedRetry,
    RetryResetOnScope,
    Reconnect,
    Exhausted,
}

#[test]
fn hegel_binding_hub_reconciles_sqlite_and_scope_history() {
    eprintln!("binding hub seed={SEED:#x}");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = [0; Reached::Exhausted as usize + 1];
    let mut writes = refresh::WriteReach::default();
    hegel::Hegel::new(|case| {
        runtime.block_on(Box::pin(binding_history(case, &mut reach, &mut writes)))
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(SEED)))
    .run();
    eprintln!(
        "binding hub scope flip/install, registration, credential add/bump/withdraw, retry/cap/reset, reconnect, exhausted: {reach:?}"
    );
    assert!(reach.iter().all(|count| *count > 0));
    writes.assert_coverage();
}

async fn binding_history(
    case: hegel::TestCase,
    reach: &mut [usize],
    writes: &mut refresh::WriteReach,
) {
    let allowed = case.draw(gs::booleans());
    let mut fixture = BindingRuntime::start(allowed).await;
    let mut history = ExpectedHistory {
        allowed,
        registered: false,
        generation: None,
        revision: 1,
        feed: fixture.connect(1, None),
    };

    for _ in 0..case.draw(gs::integers::<u8>().min_value(8).max_value(16)) {
        let previous = history.visible_generation();
        let reached = match case.draw(gs::integers::<u8>().max_value(6)) {
            0 => {
                let commits = fixture.directory.subscribe_commits().await;
                history.allowed = !history.allowed;
                fixture.allowed.store(history.allowed, Ordering::SeqCst);
                fixture.notifier.notify();
                fixture.await_publication().await;
                assert_no_store_commits(&commits);
                Reached::ScopeFlip
            }
            1 => {
                let commits = fixture.directory.subscribe_commits().await;
                history.allowed = !history.allowed;
                fixture.install_scope(history.allowed).await;
                fixture.await_publication().await;
                assert_no_store_commits(&commits);
                Reached::ScopeInstall
            }
            2 if !history.registered => {
                fixture.register_session().await;
                fixture.await_publication().await;
                history.registered = true;
                Reached::Registration
            }
            3 => {
                let generation = history.generation.unwrap_or_default() + 1;
                fixture.write_credential(generation).await;
                fixture.await_publication().await;
                if history.generation.replace(generation).is_some() {
                    Reached::CredentialBump
                } else {
                    Reached::CredentialAdd
                }
            }
            4 if history.generation.is_some() => {
                fixture.withdraw_credential().await;
                fixture.await_publication().await;
                history.generation = None;
                Reached::CredentialWithdraw
            }
            5 if history.generation.is_some() => {
                let generation = history.generation.unwrap();
                let repair_at = usize::from(
                    case.draw(
                        gs::integers::<u8>()
                            .max_value(u8::try_from(RETRY_DELAYS_SECS.len() - 1).unwrap()),
                    ),
                );
                let reset_on_scope = repair_at > 0 && case.draw(gs::booleans());
                fixture
                    .recover_corrupt_credential(&mut history, generation, repair_at, reset_on_scope)
                    .await;
                if repair_at == RETRY_DELAYS_SECS.len() - 1 {
                    reach[Reached::CappedRetry as usize] += 1;
                }
                if reset_on_scope {
                    reach[Reached::RetryResetOnScope as usize] += 1;
                }
                fixture.assert_fresh().await;
                reach[Reached::Retry as usize] += 1;
                continue;
            }
            _ => {
                history.feed = fixture.connect(history.revision, previous);
                Reached::Reconnect
            }
        };
        history.assert_converged(&fixture, previous);
        fixture.assert_fresh().await;
        reach[reached as usize] += 1;
    }

    if let Some(generation) = history.generation {
        fixture.exhaust_fence(&mut history, generation).await;
        reach[Reached::Exhausted as usize] += 1;
    }
    fixture.stop().await;
    Box::pin(writes.exercise_history(case)).await;
}

struct ExpectedHistory {
    allowed: bool,
    registered: bool,
    generation: Option<u64>,
    revision: u64,
    feed: BindingSubscription,
}

impl ExpectedHistory {
    fn visible_generation(&self) -> Option<u64> {
        (self.allowed && self.registered)
            .then_some(self.generation)
            .flatten()
    }

    fn assert_converged(&mut self, fixture: &BindingRuntime, previous: Option<u64>) {
        let current = self.visible_generation();
        if current != previous {
            self.revision += 1;
            let mut binding = expected_binding(current.or(previous).unwrap());
            if current.is_none() {
                binding.workspace_id = None;
            }
            assert_eq!(
                self.feed.changes.try_recv().unwrap(),
                Event::BindingChanged {
                    broker_epoch: fixture.hub.epoch,
                    revision: self.revision,
                    binding,
                }
            );
        }
        assert!(matches!(
            self.feed.changes.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert!(!self.feed.fence.is_cancelled());
        fixture.connect(self.revision, current);
        assert!(fixture.clock.active_waits().is_empty());
    }
}

struct NoRunningSessions;

impl LiveSessions for NoRunningSessions {
    fn is_running(&self, _: &SessionRef) -> bool {
        false
    }
}

struct BindingRuntime {
    tasks: JoinSet<()>,
    shutdown: CancellationToken,
    hub: Arc<SessionBindingHub>,
    directory: Arc<StoredSessionReadDirectory>,
    clock: Arc<ManualClock>,
    allowed: Arc<AtomicBool>,
    notifier: ReadScopeNotifier,
    sessions: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    target: SessionRef,
    attachment: ProviderRegistrationAttachment,
    binding: ProviderSessionBinding,
    credential: SessionCredentialWrite,
    root: TempDir,
}

impl BindingRuntime {
    async fn start(allow_reads: bool) -> Self {
        let mut fixture = Self::prepare(allow_reads).await;
        let hub = fixture.hub.clone();
        let directory = fixture.directory.clone();
        let shutdown = fixture.shutdown.clone();
        fixture
            .tasks
            .spawn(async move { hub.run(directory, shutdown).await });
        fixture.await_publication().await;
        fixture
    }

    async fn prepare(allow_reads: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let registry = crate::daemon_peer_registry::DaemonPeerRegistry::new(
            MACHINE.parse().unwrap(),
            ORG.parse().unwrap(),
            clock.clone(),
            Box::new(
                DaemonPeerGenerationStore::open(&root.path().join(MACHINE_LOCAL_DATABASE))
                    .await
                    .unwrap(),
            ),
        )
        .unwrap();
        let hub = Arc::new(SessionBindingHub::new(&registry));
        let mut sessions =
            ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
                .await
                .unwrap();
        let credentials = Arc::new(Mutex::new(
            CredentialsStore::open_in_directory_with_clock(root.path(), &*clock)
                .await
                .unwrap(),
        ));
        let target: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": SERVICE, "endpointId": ENDPOINT}, "sessionId": SESSION
        }))
        .unwrap();
        let attachment = ProviderRegistrationAttachment {
            machine_id: MACHINE.parse().unwrap(),
            organization_id: ORG.parse().unwrap(),
            enrollment_id: ENROLLMENT.parse().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
        };
        let binding = ProviderSessionBinding::new(CENTRAL_SESSION.parse().unwrap());
        let credential = SessionCredentialWrite::new(
            binding.central_session_id.clone(),
            attachment.machine_id.clone(),
            ORG.into(),
            ENROLLMENT.into(),
            attachment.workspace_id.clone(),
            StoredCredentialHarness::parse("claude").unwrap(),
            SERVICE.into(),
            ENDPOINT.into(),
            SESSION.parse().unwrap(),
            vec![1, 2, 3],
        )
        .unwrap();
        record_launch(&mut sessions, &target, &attachment).await;
        let allowed = Arc::new(AtomicBool::new(allow_reads));
        let notifier = restrict_reads(&mut sessions, allowed.clone());
        let sessions = Arc::new(Mutex::new(sessions));
        let directory = Arc::new(StoredSessionReadDirectory::new(
            sessions.clone(),
            credentials.clone(),
            Arc::new(NoRunningSessions),
        ));
        let shutdown = CancellationToken::new();
        Self {
            tasks: JoinSet::new(),
            shutdown,
            hub,
            directory,
            clock,
            allowed,
            notifier,
            sessions,
            credentials,
            target,
            attachment,
            binding,
            credential,
            root,
        }
    }

    async fn install_scope(&mut self, allow_reads: bool) {
        self.allowed = Arc::new(AtomicBool::new(allow_reads));
        let mut sessions = self.sessions.lock().await;
        self.notifier = restrict_reads(&mut sessions, self.allowed.clone());
    }

    async fn register_session(&self) {
        self.sessions
            .lock()
            .await
            .save_provider_registration(&self.target, &self.attachment, &self.binding, 30)
            .await
            .unwrap();
    }

    async fn write_credential(&self, generation: u64) {
        let write = self
            .credential
            .clone()
            .with_attachment_generation(i64::try_from(generation).unwrap())
            .unwrap();
        self.credentials
            .lock()
            .await
            .upsert_authorized_session_credential(&write, 40)
            .await
            .unwrap();
    }

    async fn withdraw_credential(&self) {
        assert!(
            self.credentials
                .lock()
                .await
                .delete_session_credential(self.credential.central_session_id())
                .await
                .unwrap()
        );
    }

    async fn overwrite_stored_generation(&self, generation: u64) {
        // The normal write API rejects zero. Direct SQL also leaves the store's commit watch quiet.
        let output = Command::new("sqlite3")
            .args(["-batch", "-bail"])
            .arg(self.root.path().join(CREDENTIALS_DATABASE))
            .arg(format!(
                "UPDATE session_credentials SET attachment_generation = {generation} \
                 WHERE central_session_id = '{CENTRAL_SESSION}'; SELECT changes();"
            ))
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "fixture generation write failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"1\n");
    }

    async fn recover_corrupt_credential(
        &self,
        history: &mut ExpectedHistory,
        generation: u64,
        repair_at: usize,
        reset_on_scope: bool,
    ) {
        let commits = self.directory.subscribe_commits().await;
        self.overwrite_stored_generation(0).await;
        self.notifier.notify();
        self.await_publication().await;
        let previous_revision = history.revision;
        for (index, seconds) in RETRY_DELAYS_SECS
            .into_iter()
            .enumerate()
            .take(repair_at + 1)
        {
            self.assert_fenced(&mut history.feed).await;
            history.revision += 1;
            let mut delay = Duration::from_secs(seconds);
            self.assert_retry_deadline(delay);
            if index == repair_at {
                if reset_on_scope {
                    self.notifier.notify();
                    self.await_publication().await;
                    self.assert_fenced(&mut history.feed).await;
                    history.revision += 1;
                    delay = Duration::from_secs(1);
                    self.assert_retry_deadline(delay);
                }
                self.overwrite_stored_generation(generation).await;
                assert_no_store_commits(&commits);
                self.assert_fenced(&mut history.feed).await;
            }
            self.clock.advance(delay).unwrap();
            self.await_publication().await;
        }

        assert!(history.revision > previous_revision);
        history.feed = self.connect(history.revision, history.visible_generation());
        history.assert_converged(self, history.visible_generation());
    }

    fn assert_retry_deadline(&self, delay: Duration) {
        let deadline = self.clock.monotonic_now().after(delay);
        assert!(
            self.clock.has_not_due_check_now(deadline),
            "the hub did not poll the expected {delay:?} backoff"
        );
        let waits = self.clock.active_waits();
        assert_eq!(waits.len(), 1);
        assert_eq!(waits[0].deadline, deadline);
    }

    async fn exhaust_fence(&mut self, history: &mut ExpectedHistory, generation: u64) {
        self.hub.state.lock().unwrap().revision = u64::MAX;
        history.feed = self.connect(u64::MAX, history.visible_generation());
        self.overwrite_stored_generation(0).await;
        self.notifier.notify();
        self.await_publication().await;
        self.assert_fenced(&mut history.feed).await;
        assert!(self.hub.state.lock().unwrap().exhausted);
        assert!(self.clock.active_waits().is_empty());
        assert!(
            self.tasks.try_join_next().is_none(),
            "exhausted hub exited before shutdown"
        );

        self.overwrite_stored_generation(generation).await;
        let healthy_rows = self
            .directory
            .registered_workspaces(&self.hub.machine, ORG)
            .await
            .unwrap();
        assert_eq!(
            self.hub.publish(table(healthy_rows)),
            PublishOutcome::RevisionExhausted
        );
        self.assert_fenced(&mut history.feed).await;
        assert_eq!(self.hub.state.lock().unwrap().revision, u64::MAX);
    }

    fn connect(&self, revision: u64, generation: Option<u64>) -> BindingSubscription {
        let feed = self.hub.subscribe(MACHINE.parse().unwrap()).unwrap();
        assert_eq!(
            feed.snapshot,
            [Event::SnapshotChunk {
                broker_epoch: self.hub.epoch,
                revision,
                chunk_index: 0,
                last: true,
                bindings: generation.into_iter().map(expected_binding).collect(),
            }]
        );
        feed
    }

    async fn assert_fenced(&self, feed: &mut BindingSubscription) {
        assert!(feed.fence.is_cancelled());
        assert_eq!(feed.next().await, Err(FeedRefusal::Unavailable));
        assert!(matches!(
            self.hub.subscribe(MACHINE.parse().unwrap()),
            Err(FeedRefusal::Unavailable)
        ));
    }

    async fn await_publication(&self) {
        self.hub.published.notified().await;
    }

    async fn stop(mut self) {
        self.shutdown.cancel();
        while let Some(result) = self.tasks.join_next().await {
            result.unwrap();
        }
    }
}

fn expected_binding(generation: u64) -> Binding {
    Binding {
        service_id: SERVICE.into(),
        endpoint_id: ENDPOINT.into(),
        session_id: SESSION.into(),
        workspace_id: Some(WORKSPACE.parse().unwrap()),
        attachment_generation: generation,
    }
}

fn restrict_reads(
    sessions: &mut ProviderOperationStore,
    allowed: Arc<AtomicBool>,
) -> ReadScopeNotifier {
    sessions.restrict_registered_reads(move |_, _| allowed.load(Ordering::SeqCst))
}

fn assert_no_store_commits(commits: &switchboard_session_read_service::BindingChanges) {
    assert!(!commits.sessions.has_changed().unwrap());
    assert!(!commits.credentials.has_changed().unwrap());
}

async fn record_launch(
    sessions: &mut ProviderOperationStore,
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
) {
    let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).unwrap();
    let record = ProviderSessionRecord {
        desired_state: Default::default(),
        target: target.clone(),
        working_directory: "/fixture/project".to_owned().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        antigravity_account_id: None,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    sessions
        .record_provider_launch(
            &record,
            attachment,
            &ProviderRegistrationLaunch {
                central_grant_origin: false,
                agent_program: StoredHarness::Claude,
                session_kind: StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
}

#[path = "archives/archived_binding_test.rs"]
mod archived;
