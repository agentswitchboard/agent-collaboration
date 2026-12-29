//! Start and address a session-owner task through the controller registry.

use crate::session_authority::{WorkspacePluginResolver, WorkspacePluginsUnavailable};
use crate::session_owner_task::OwnerMailboxUnavailable;
use crate::{
    session_owner_calls::{InputAcceptance, OwnedSettlement, SessionOwnerCalls},
    session_owner_execution::SessionOwnerExecution,
    session_owner_lifecycle_reports::{
        BoundSessionHarness, SessionHarnessProvider, SessionOwnerLifecycleReports,
    },
    session_owner_publication::SessionOwnerPublisher,
    session_owner_registry::{RegisteredOwner, SessionOwnerRegistry},
    session_owner_storage::SessionOwnerStorage,
};
use collaboration_protocol::{SessionId, SessionRef};
use provider_session_machines::session_owner::{
    ConnectionEpoch, OwnerEvent, SessionOwnerRejection, SessionSnapshot,
};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
#[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
use switchboard_harness_shared_mechanics::work_observation::WorkObservationSink;
use switchboard_session_events::{ProviderSessionEventHub, SaveWait};
use switchboard_session_store_contracts::SessionStore;

use tokio::sync::{oneshot, watch};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum OwnerDoorError {
    #[error(transparent)]
    Mailbox(#[from] OwnerMailboxUnavailable),
    #[error("the Router couldn't prepare this session's owner")]
    Unavailable,
    #[error("the session owner refused the command: {rejection:?}")]
    Refused {
        rejection: SessionOwnerRejection,
        snapshot: Option<Box<SessionSnapshot>>,
    },
    #[error("the session owner stopped before giving a result")]
    OwnerStopped,
}

test_visible! {
    pub(crate) type SnapshotObservers = Arc<Mutex<Vec<(u64, Arc<dyn SessionOwnerSnapshotObserver>)>>>;
}

pub struct SessionOwnerDoor {
    store: Arc<dyn SessionStore>,
    registry: Arc<SessionOwnerRegistry>,
    workspace_plugins: std::sync::OnceLock<Arc<dyn WorkspacePluginResolver>>,
    clock: Arc<dyn RuntimeClock>,
    hub: Arc<ProviderSessionEventHub>,
    #[cfg(any(test, feature = "test-support"))]
    hold_writer_capacity: Option<Arc<HoldProviderWriterCapacity>>,
    provider: Arc<SessionHarnessProvider>,
    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    work_observer: Option<Arc<dyn WorkObservationSink>>,
    connection: ConnectionEpoch,
    retired: CancellationToken,
    intake_ended: CancellationToken,
    session_tasks: TaskTracker,
    save_waits: OnceLock<Vec<(SessionId, SaveWait)>>,
    stop_readers: CancellationToken,
    reader_tasks: TaskTracker,
    shutdown: CancellationToken,
    tasks: TaskTracker,
    publications: TaskTracker,
    sessions: Mutex<BTreeMap<SessionRef, Arc<SessionOwnerAddress>>>,
    snapshot_observers: SnapshotObservers,
    observer_installed: watch::Sender<u64>,
    owner_sequence: Arc<AtomicU64>,
    mcp_tokens: Option<crate::session_mcp_token_port::TokenCustody>,
    #[cfg(any(test, feature = "test-support"))]
    pub preparation_fixture: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
}

#[cfg(any(test, feature = "test-support"))]
pub trait WarmModelLookup: Send + Sync {
    fn confirmed_model(
        &self,
        session: &str,
    ) -> Option<provider_session_machines::session_setting_machine::SettingValueId>;
}

pub trait SessionOwnerSnapshotObserver: Send + Sync + 'static {
    fn observe(
        &self,
        session: &str,
        owner_seq: u64,
        previous: &SessionSnapshot,
        current: &SessionSnapshot,
    );

    #[cfg(any(test, feature = "test-support"))]
    fn warm_models_for_test(&self) -> Option<&dyn WarmModelLookup> {
        None
    }
}

#[cfg(any(test, feature = "test-support"))]
pub type HoldProviderWriterCapacity = dyn Fn() -> Box<dyn Send> + Send + Sync;

pub struct SessionOwnerAddress {
    saves: Arc<switchboard_session_events::SessionSaves>,
    #[cfg(any(test, feature = "test-support"))]
    deliveries: TaskTracker,
    #[cfg(any(test, feature = "test-support"))]
    task_abort: std::sync::OnceLock<tokio::task::AbortHandle>,
    pub(crate) owner: RegisteredOwner,
    pub(crate) calls: Arc<SessionOwnerCalls>,
    storage: SessionOwnerStorage,
    provider: Arc<SessionHarnessProvider>,
    #[cfg(any(test, feature = "test-support"))]
    hold_writer_capacity: Option<Arc<HoldProviderWriterCapacity>>,
    #[cfg(any(test, feature = "test-support"))]
    pub preparation_fixture: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
}

test_visible! {
    pub(crate) struct OwnerDeliveryHandle {
        pub accepted: oneshot::Receiver<InputAcceptance>,
        pub terminal: oneshot::Receiver<OwnedSettlement>,
    }
}

impl SessionOwnerDoor {
    test_visible! {
        pub(crate) fn new(
            #[cfg(any(test, feature = "test-support"))] hold_writer_capacity: Option<
                Arc<HoldProviderWriterCapacity>,
            >,
            build_provider: impl FnOnce(TaskTracker) -> Arc<SessionHarnessProvider>,
            clock: Arc<dyn RuntimeClock>,
            store: Arc<dyn SessionStore>,
            hub: Arc<ProviderSessionEventHub>,
            retired: CancellationToken,
            #[cfg(any(test, feature = "test-support"))] preparation_fixture: Arc<
                crate::session_owner_preparation_fixture::PreparationFixture,
            >,
        ) -> Self {
            let tasks = TaskTracker::new();
            let provider = build_provider(tasks.clone());
            let shutdown = CancellationToken::new();
            Self {
                store: store.clone(),
                workspace_plugins: Default::default(),
                registry: Arc::new(SessionOwnerRegistry::new(
                    store,
                    clock.clone(),
                )),
                clock,
                hub,
                #[cfg(any(test, feature = "test-support"))]
                hold_writer_capacity,
                provider,
                #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
                work_observer: None,
                connection: ConnectionEpoch(Uuid::now_v7()),
                retired,
                intake_ended: CancellationToken::new(),
                session_tasks: TaskTracker::new(),
                save_waits: OnceLock::new(),
                stop_readers: shutdown.child_token(),
                reader_tasks: TaskTracker::new(),
                shutdown,
                tasks,
                publications: TaskTracker::new(),
                sessions: Mutex::default(),
                snapshot_observers: Arc::default(),
                observer_installed: watch::channel(0).0,
                owner_sequence: Arc::new(AtomicU64::new(0)),
                mcp_tokens: None,
                #[cfg(any(test, feature = "test-support"))]
                preparation_fixture,
            }
        }
    }

    pub(crate) fn with_owner_sequence(mut self, owner_sequence: Arc<AtomicU64>) -> Self {
        self.owner_sequence = owner_sequence;
        self
    }

    pub(crate) fn with_mcp_tokens(
        mut self,
        mcp_tokens: Option<crate::session_mcp_token_port::TokenCustody>,
    ) -> Self {
        self.mcp_tokens = mcp_tokens;
        self
    }

    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    test_visible! {
        pub(crate) fn with_work_observer(mut self, observer: Arc<dyn WorkObservationSink>) -> Self {
            self.work_observer = Some(observer);
            self
        }
    }

    pub fn install_workspace_plugins(&self, plugins: Arc<dyn WorkspacePluginResolver>) {
        self.workspace_plugins.get_or_init(|| plugins);
    }

    test_visible! {
        pub(crate) fn workspace_plugins(&self) -> Option<&Arc<dyn WorkspacePluginResolver>> {
            self.workspace_plugins.get()
        }
    }

    test_visible! {
        pub(crate) async fn prepare_workspace_plugins(
            &self,
            setup: &mut provider_session_machines::harness_lifecycle::OpenSetup,
            workspace: Option<&workspace_ids::WorkspaceId>,
        ) -> Result<(), WorkspacePluginsUnavailable> {
            setup.workspace_plugin_paths = match (self.workspace_plugins(), workspace) {
                (Some(plugins), Some(workspace)) => plugins.paths(workspace).await?,
                _ => Vec::new(),
            };
            Ok(())
        }
    }

    pub(crate) fn install_binding_permit(
        &self,
        binding: Arc<crate::binding_dispatch_permit::BindingUncertainty>,
    ) {
        self.registry.install_binding_permit(binding);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn wait_for_accepted_mark_fixture(
        &self,
        target: &SessionRef,
        operation: &collaboration_protocol::OperationId,
    ) -> Result<(), OwnerDoorError> {
        let session = self
            .registry
            .session(target)
            .ok_or(OwnerDoorError::Unavailable)?;
        session.lane.wait_for_accepted_mark(operation).await;
        Ok(())
    }

    test_visible! {
        pub(crate) fn open(
            self: &Arc<Self>,
            target: SessionRef,
            work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
        ) -> Result<Arc<SessionOwnerAddress>, OwnerDoorError> {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.retired.is_cancelled() {
                return Err(OwnerDoorError::Unavailable);
            }
            if let Some(owner) = sessions.get(&target) {
                return Ok(Arc::clone(owner));
            }
            let registered = self.registry.get_or_insert(target.clone(), self.connection);
            let Some((launch, lane)) = registered.launch else {
                return Err(OwnerDoorError::Unavailable);
            };
            let (session, ports) = self.prepare_adopted(
                target.clone(),
                registered.session,
                Some(lane),
                None,
                work_roots.clone(),
            ).inspect_err(|_| {
                self.registry.discard_unlaunched(&target, launch.owner.address.incarnation);
            })?;
            self.run_registered_inner(
                target.clone(),
                launch.task,
                ports,
                session.clone(),
                work_roots,
            );
            sessions.insert(target, session.clone());
            Ok(session)
        }
    }

    fn prepare_adopted(
        &self,
        target: SessionRef,
        registered: crate::session_owner_registry::RegisteredSession,
        lane: Option<crate::session_store_lane::SessionStoreLaneTask>,
        replaced: Option<provider_session_machines::session_owner::OwnerIncarnation>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
    ) -> Result<(Arc<SessionOwnerAddress>, SessionOwnerExecution), OwnerDoorError> {
        let bound = self.bind(&registered.owner, self.shutdown.clone());
        self.prepare_adopted_with_binding(target, registered, lane, replaced, work_roots, bound)
    }

    fn bind(&self, owner: &RegisteredOwner, stopped: CancellationToken) -> BoundSessionHarness {
        let observations = SessionOwnerLifecycleReports::new(owner.address, &owner.handle, stopped);
        #[cfg(any(test, feature = "test-support"))]
        let observations = {
            let fixture = self.preparation_fixture.clone();
            observations.with_harness_loss_hold(Box::new(move || fixture.hold_harness_loss()))
        };
        let observations = Arc::new(observations);
        let binding = self.provider.bind(owner.address, observations.clone());
        BoundSessionHarness {
            binding,
            observations,
        }
    }

    fn prepare_adopted_with_binding(
        &self,
        target: SessionRef,
        registered: crate::session_owner_registry::RegisteredSession,
        lane: Option<crate::session_store_lane::SessionStoreLaneTask>,
        replaced: Option<provider_session_machines::session_owner::OwnerIncarnation>,
        work_roots: crate::provider_session_setup::session_work_roots::ProviderWorkRoots,
        bound: BoundSessionHarness,
    ) -> Result<(Arc<SessionOwnerAddress>, SessionOwnerExecution), OwnerDoorError> {
        let session_id = String::from(target.session_id.clone());
        let board = collaboration_protocol::ProviderIdentity::session_to_board(&target)
            .map_err(|_| OwnerDoorError::Unavailable)?;
        let (inbox, publisher_task) = self.hub.owner_inbox(
            board.clone(),
            NonZeroUsize::new(16).unwrap_or(NonZeroUsize::MIN),
        );
        // A fresh worker has an empty inbox even when the door is replacing a failed owner.
        let expected = if publisher_task.is_some() {
            None
        } else {
            replaced.map(|old| old.0)
        };
        inbox
            .install_incarnation(expected, registered.owner.address.incarnation.0)
            .map_err(|_| OwnerDoorError::Unavailable)?;
        if let Some(publisher) = publisher_task {
            self.reader_tasks
                .spawn(publisher.run(self.stop_readers.clone()));
        }
        if let Some(lane) = lane {
            self.tasks
                .spawn(lane.run_tracked(self.shutdown.clone(), self.tasks.clone()));
        }
        let calls = Arc::new(SessionOwnerCalls::default());
        let registered_owner = registered.owner;
        let mut storage = SessionOwnerStorage::new(
            registered.lane,
            self.tasks.clone(),
            registered_owner.handle.snapshots(),
        );
        storage.workspace_plugins = self.workspace_plugins().cloned();
        let publisher = SessionOwnerPublisher::new(
            switchboard_session_events::DurablePublisher::for_hub_session(&self.hub, &board, inbox),
            self.clock.clone(),
            self.tasks.clone(),
            self.publications.clone(),
        );
        let saves = publisher.saves.clone();
        #[cfg(any(test, feature = "test-support"))]
        let deliveries = publisher.deliveries.clone();
        let ports = SessionOwnerExecution::new(
            target,
            bound.binding,
            bound.observations,
            storage.clone(),
            publisher,
            calls.clone(),
            work_roots,
        )
        .with_mcp_tokens(self.mcp_tokens.clone(), self.shutdown.clone());
        #[cfg(any(test, feature = "test-support"))]
        let ports = ports.with_preparation_fixture(self.preparation_fixture.clone());
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let ports = ports.with_work_observer(self.work_observer.clone());
        let snapshots = registered_owner.handle.snapshots();
        let owner_seq = self.owner_sequence.fetch_add(1, Ordering::AcqRel);
        self.tasks.spawn(observe_snapshots_inner(
            session_id,
            owner_seq,
            snapshots,
            Arc::clone(&self.snapshot_observers),
            self.observer_installed.subscribe(),
            self.shutdown.clone(),
            registered.owner_stopped,
        ));
        let session = Arc::new(SessionOwnerAddress {
            saves,
            #[cfg(any(test, feature = "test-support"))]
            deliveries,
            #[cfg(any(test, feature = "test-support"))]
            task_abort: std::sync::OnceLock::new(),
            owner: registered_owner,
            calls,
            storage,
            provider: self.provider.clone(),
            #[cfg(any(test, feature = "test-support"))]
            hold_writer_capacity: self.hold_writer_capacity.clone(),
            #[cfg(any(test, feature = "test-support"))]
            preparation_fixture: self.preparation_fixture.clone(),
        });
        Ok((session, ports))
    }

    pub(crate) async fn cancel_waiting_inputs(&self) {
        let owners: Vec<_> = self
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for owner in owners {
            let queue = owner.snapshots().borrow().queue.clone();
            for entry in queue {
                if !entry.started {
                    let _settled = owner.cancel_queued(entry.input.input).await;
                }
            }
        }
    }

    /// A session of this worker with a running turn or a message in its queue, if any.
    pub fn busy_session(&self) -> Option<String> {
        use provider_session_machines::ProviderSessionActivity;
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|(_, owner)| {
                let snapshots = owner.snapshots();
                let snapshot = snapshots.borrow();
                snapshot.activity() == ProviderSessionActivity::Running
                    || !snapshot.queue.is_empty()
            })
            .map(|(target, _)| String::from(target.session_id.clone()))
    }

    pub(crate) fn existing_owners(&self) -> Vec<(SessionRef, Arc<SessionOwnerAddress>)> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(target, owner)| (target.clone(), Arc::clone(owner)))
            .collect()
    }

    pub fn existing(&self, target: &SessionRef) -> Option<Arc<SessionOwnerAddress>> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(target)
            .cloned()
    }

    test_visible! {
        /// A durable Central ending withdraws the exact local generation.
        pub(crate) async fn retire_centrally_settled(&self, target: &SessionRef) {
            use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

            if let Some(owner) = self.existing(target)
                && let SessionLifecycle::Loading { generation, .. } | SessionLifecycle::Live { generation } =
                    owner.snapshots().borrow().lifecycle
            {
                let _reported = owner.report_event(OwnerEvent::SessionSettled(generation));
            }
            let registration = self
                .store
                .lock()
                .await
                .provider_registration_state(target)
                .await;
            use switchboard_session_store_contracts::{
                ProviderRegistrationState, ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
            };
            if let Ok(Some(ProviderRegistrationState::Ended { ending, .. })) = registration {
                if matches!(ending, ProviderSessionEnding::Settled {
                    settlement: StoredSessionSettlement::Ended { cause: StoredEndCause::EndedForGood {}, .. }, ..
                }) {
                    if let Err(error) = self.hub.publish_saved_state(target, session_event_model::SessionState::Archived).await {
                        tracing::warn!(?error, "could not publish archived session");
                    }
                } else if let Ok(session) = collaboration_protocol::ProviderIdentity::session_to_board(target) {
                    let _retired = self.hub.retire_attachment_history(&session).await;
                }
            }
        }
    }

    test_visible! {
        pub(crate) fn existing_provider_session(&self, provider_id: &str) -> Option<Arc<SessionOwnerAddress>> {
            self.sessions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .find(|(target, _)| String::from(target.session_id.clone()) == provider_id)
                .map(|(_, owner)| owner.clone())
        }
    }

    test_visible! {
        pub(crate) fn install_snapshot_observer(&self, observer: Arc<dyn SessionOwnerSnapshotObserver>) {
            let mut observers = self
                .snapshot_observers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let next = observers.len() as u64 + 1;
            observers.push((next, observer));
            self.observer_installed.send_replace(next);
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn observe_snapshots(
    session: String,
    owner_seq: u64,
    snapshots: watch::Receiver<SessionSnapshot>,
    observers: SnapshotObservers,
    installed: watch::Receiver<u64>,
    stopped: CancellationToken,
    owner_stopped: CancellationToken,
) -> impl Future<Output = ()> {
    observe_snapshots_inner(
        session,
        owner_seq,
        snapshots,
        observers,
        installed,
        stopped,
        owner_stopped,
    )
}

fn observe_snapshots_inner(
    session: String,
    owner_seq: u64,
    mut snapshots: watch::Receiver<SessionSnapshot>,
    observers: SnapshotObservers,
    mut installed: watch::Receiver<u64>,
    stopped: CancellationToken,
    owner_stopped: CancellationToken,
) -> impl Future<Output = ()> {
    use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

    let mut previous = snapshots.borrow_and_update().clone();
    async move {
        let mut known = 0;
        loop {
            let selected = observers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            for (id, observer) in &selected {
                if *id <= known {
                    continue;
                }
                if let SessionLifecycle::Live { generation } = previous.lifecycle {
                    let mut before = previous.clone();
                    before.lifecycle = SessionLifecycle::NotLoaded { last: generation };
                    before.foreground = None;
                    observer.observe(&session, owner_seq, &before, &previous);
                }
                known = *id;
            }
            tokio::select! {
                biased;
                changed = snapshots.changed() => {
                    if changed.is_err() || owner_stopped.is_cancelled() { break; }
                    let next = snapshots.borrow_and_update().clone();
                    for (_, observer) in &selected { observer.observe(&session, owner_seq, &previous, &next); }
                    previous = next;
                }
                changed = installed.changed() => { if changed.is_err() { break; } }
                () = owner_stopped.cancelled() => break,
                () = stopped.cancelled() => break,
            }
        }
        if !owner_stopped.is_cancelled() {
            let next = snapshots.borrow_and_update().clone();
            if next != previous {
                let selected = observers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                for (_, observer) in &selected {
                    observer.observe(&session, owner_seq, &previous, &next);
                }
                previous = next;
            }
        }
        if let SessionLifecycle::Live { generation } = previous.lifecycle {
            let mut unloaded = previous.clone();
            unloaded.lifecycle = SessionLifecycle::NotLoaded { last: generation };
            let selected = observers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            for (_, observer) in &selected {
                observer.observe(&session, owner_seq, &previous, &unloaded);
            }
        }
    }
}

#[path = "session_owner_door_address.rs"]
mod address;

#[path = "session_owner_door_creation.rs"]
mod creation;
test_visible! { pub(crate) use creation::{OwnerCreateFailure, OwnerCreateReport}; }

#[path = "session_owner_door_recovery.rs"]
mod recovery;

#[path = "session_owner_door_shutdown.rs"]
mod shutdown;

#[cfg(any(test, feature = "test-support"))]
#[path = "door_observation_fixture.rs"]
mod observation_fixture;
