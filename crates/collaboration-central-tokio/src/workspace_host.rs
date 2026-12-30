//! Native composition of org cores over the statement-only SQLite capability.
use crate::{
    kek_ledger::{NativeFleetRegistry, fleet_registry_floor_sync_hook},
    machine_push_registry::MachinePushRegistry,
    object_storage::{
        ObjectStorage,
        direct_mail::{NativeDirectMessageStore, NativeS4aWakeTransactions},
        session_transaction_owner::{NativeSessionTransactions, fill_session_secret},
    },
    sign_in_trust::NativeSignInTrust,
    workspace_ticket_custody::{NativeTicketCustody, TicketFeedWakes, TicketKeyDocument},
};
use fleet_contracts::{
    WorkspaceRequest as WorkspaceRpcRequest, WorkspaceResponse, WorkspaceServiceProtocol,
    WorkspaceStatusFailure,
};
use fleet_rpc::{CallFailure, Envelope, Transport, dispatch};
use fleet_workspace_service::WorkspaceService;
#[path = "workspace_alarm_owner.rs"]
mod workspace_alarm_owner;
#[path = "workspace_approval_delivery.rs"]
pub(crate) mod workspace_approval_delivery;
#[cfg(feature = "test-support")]
#[path = "workspace_host_fixtures.rs"]
mod workspace_host_fixtures;
#[path = "workspace_machine_change_push.rs"]
mod workspace_machine_change_push;
#[path = "workspace_remote_create.rs"]
mod workspace_remote_create;
#[path = "workspace_signin_port.rs"]
mod workspace_signin_port;
use central_link_call_composition::OrganizationLinkDispatcher;
use central_link_protocol::{FreshCorrelationId, MacCallAddress, MacLinkRpc};
use central_storage::{
    BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreCall, StoreFailure, StoreReply,
};
use collaboration_central_core::{
    MacCallResult, SignInTrustSettings, TYPED_LINK_CALL_TIMEOUT, WorkspaceCaller, WorkspaceRuntime,
    finish_mac_call, ticket_key_envelope::KekDocument,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::{ClockIds, FleetRuntime};
use fleet_runtime_ports::{CentralStore, Clock, IdSource, SyncTime, WorkspaceStores};
use router_clock::RuntimeClock;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;
use workspace_alarm_owner::WorkspaceAlarmOwner;
use workspace_ids::MachineId;
use workspace_model::central_mail::{CentralMailRequest, CentralMailResult};
use workspace_model::{WorkspaceId, WorkspaceReply, WorkspaceRequest};

impl CentralStore for ObjectStorage {
    async fn run_batch(&self, batch: StatementBatch) -> Result<BatchOutcome, StoreFailure> {
        ObjectStorage::run_batch(self, batch).await
    }
    async fn read(&self, statement: Statement) -> Result<ReadOutcome, StoreFailure> {
        ObjectStorage::read(self, statement).await
    }
    async fn read_timed_due_entries(
        &self,
        query: fleet_runtime_ports::DueListQuery,
    ) -> Result<Vec<fleet_runtime_ports::DueEntry>, StoreFailure> {
        ObjectStorage::read_timed_due_entries(self, query).await
    }

    async fn engine_alarm_inputs(&self) -> Result<central_storage::EngineAlarmTimes, StoreFailure> {
        ObjectStorage::engine_alarm_inputs(self).await
    }

    async fn published_alarm(&self) -> Result<Option<chrono::DateTime<chrono::Utc>>, StoreFailure> {
        ObjectStorage::published_alarm(self)
    }

    fn alarm_waits_for_publication(&self) -> bool {
        ObjectStorage::alarm_waits_for_publication(self)
    }
}
#[derive(Clone)]
struct ClockHandle(Arc<dyn RuntimeClock>);
impl Clock for ClockHandle {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(runtime_primitives::Clock::now(self.0.as_ref()).unix_millis())
    }
}
#[derive(Clone)]
pub struct TokioWorkspaceStores {
    root: PathBuf,
    stores: Arc<Mutex<BTreeMap<WorkspaceId, Arc<ObjectStorage>>>>,
}
impl TokioWorkspaceStores {
    /// Use the fixture's existing object storage for both legacy and typed calls.
    #[cfg(feature = "test-support")]
    pub fn with_fixture_store(root: PathBuf, id: WorkspaceId, store: Arc<ObjectStorage>) -> Self {
        Self {
            root,
            stores: Arc::new(Mutex::new(BTreeMap::from([(id, store)]))),
        }
    }

    async fn store(&self, id: &WorkspaceId) -> Result<Arc<ObjectStorage>, StoreFailure> {
        let mut stores = self.stores.lock().await;
        if let Some(store) = stores.get(id) {
            return Ok(store.clone());
        }
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let store = Arc::new(ObjectStorage::new(
            self.root.join(format!("{id}.sqlite")),
            Arc::new(fleet_storage_schema::workspace_migrations::workspace_migrator()),
        ));
        stores.insert(id.clone(), store.clone());
        Ok(store)
    }
}
impl WorkspaceStores for TokioWorkspaceStores {
    async fn call_workspace(
        &self,
        workspace: &WorkspaceId,
        call: StoreCall,
    ) -> Result<StoreReply, StoreFailure> {
        let store = self.store(workspace).await?;
        match call {
            StoreCall::Read(statement) => store.read(statement).await.map(StoreReply::Read),
            StoreCall::Batch(mut batch) => {
                batch.alarm = central_storage::AlarmUpdate::Unchanged;
                store.run_batch(batch).await.map(StoreReply::Batch)
            }
        }
    }
}
impl Transport<WorkspaceServiceProtocol> for TokioWorkspaceStores {
    async fn exchange(
        &self,
        request: Envelope<WorkspaceId, WorkspaceRpcRequest>,
    ) -> Result<Envelope<WorkspaceId, WorkspaceResponse>, CallFailure> {
        let workspace = request.target.clone();
        dispatch::<WorkspaceServiceProtocol, _, _>(&workspace, request, |call| async {
            let store = match self.store(&workspace).await {
                Ok(store) => store,
                Err(_) => return call.unavailable_reply(WorkspaceStatusFailure::Unavailable),
            };
            match store.workspace_pool().await {
                Ok(pool) => {
                    fleet_contracts::dispatch_workspace_request(&WorkspaceService::new(pool), call)
                        .await
                }
                Err(_) => call.unavailable_reply(WorkspaceStatusFailure::Unavailable),
            }
        })
        .await
        .map_err(|_| CallFailure::NeverReached)
    }
}

/// One process-local owner of each org, with workspace stores shared by their UUID.
pub struct TokioWorkspaceHost {
    root: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    fleet_registry: Arc<NativeFleetRegistry>,
    sign_in: Option<Arc<NativeSignInTrust>>,
    stores: TokioWorkspaceStores,
    orgs:
        Mutex<BTreeMap<OrganizationId, Arc<WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>>>>,
    alarms: Mutex<Vec<WorkspaceAlarmOwner>>,
    pub(crate) push_registry: MachinePushRegistry,
    pub(crate) person_sockets: collaboration_central_core::PersonConnectionRegistry,
    approval_deadline_tasks: workspace_approval_delivery::ApprovalDeadlineTasks,
    ticket_keys: TicketKeyDocument,
    pub(crate) live_change_wakes: crate::live_change_wakes::LiveChangeWakes,
    pub(crate) ticket_feed_wakes: TicketFeedWakes,
    #[cfg(feature = "test-support")]
    fixture_link_calls: bool,
    #[cfg(feature = "test-support")]
    pre_open_engine_read_faults:
        std::sync::Mutex<BTreeMap<OrganizationId, fleet_runtime::EngineReadFault>>,
}
impl TokioWorkspaceHost {
    pub async fn open(root: &Path, clock: Arc<dyn RuntimeClock>) -> Result<Self, StoreFailure> {
        Self::open_configured(
            root,
            clock,
            None,
            #[cfg(feature = "test-support")]
            BTreeMap::new(),
        )
        .await
    }

    /// Sign-in trust is supplied before reopening any on-disk organization.
    /// A deployment whose audiences collide or whose web origins are not
    /// 1..=4 unique comma-separated canonical origins is refused before serving links.
    pub async fn open_with_signin(
        root: &Path,
        clock: Arc<dyn RuntimeClock>,
        settings: SignInTrustSettings,
    ) -> Result<Self, StoreFailure> {
        Self::open_configured(
            root,
            clock,
            Some(settings),
            #[cfg(feature = "test-support")]
            BTreeMap::new(),
        )
        .await
    }

    /// Arm one discovery fault per organization before eager recovery opens its store.
    #[cfg(feature = "test-support")]
    pub async fn open_with_signin_and_pre_open_read_faults(
        root: &Path,
        clock: Arc<dyn RuntimeClock>,
        sign_in: SignInTrustSettings,
        pre_open_read_faults: BTreeMap<OrganizationId, fleet_runtime::EngineReadFault>,
    ) -> Result<Self, StoreFailure> {
        Self::open_configured(root, clock, Some(sign_in), pre_open_read_faults).await
    }

    async fn open_configured(
        root: &Path,
        clock: Arc<dyn RuntimeClock>,
        settings: Option<SignInTrustSettings>,
        #[cfg(feature = "test-support")] pre_open_read_faults: BTreeMap<
            OrganizationId,
            fleet_runtime::EngineReadFault,
        >,
    ) -> Result<Self, StoreFailure> {
        let sign_in = match settings {
            Some(settings) => {
                if !settings.link_trust_is_valid() {
                    return Err(StoreFailure::Unavailable);
                }
                let trust =
                    NativeSignInTrust::new(settings).map_err(|_| StoreFailure::Unavailable)?;
                Some(Arc::new(trust))
            }
            None => None,
        };
        tokio::fs::create_dir_all(root.join("central"))
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        let ledger_clock_handle = ClockHandle(clock.clone());
        let ledger_ids: Arc<dyn IdSource> = Arc::new(ClockIds::new(ledger_clock_handle.clone()));
        let ledger_clock: Arc<dyn Clock> = Arc::new(ledger_clock_handle);
        let fleet_registry = Arc::new(NativeFleetRegistry::open_under_root(
            root,
            ledger_clock,
            ledger_ids,
        ));
        let host = Self {
            root: root.to_owned(),
            clock,
            fleet_registry,
            sign_in,
            stores: TokioWorkspaceStores {
                root: root.join("workspace-stores"),
                stores: Default::default(),
            },
            orgs: Default::default(),
            alarms: Default::default(),
            push_registry: MachinePushRegistry::default(),
            person_sockets: Default::default(),
            approval_deadline_tasks: Default::default(),
            ticket_keys: TicketKeyDocument::default(),
            live_change_wakes: Default::default(),
            ticket_feed_wakes: TicketFeedWakes::default(),
            #[cfg(feature = "test-support")]
            fixture_link_calls: false,
            #[cfg(feature = "test-support")]
            pre_open_engine_read_faults: std::sync::Mutex::new(pre_open_read_faults),
        };
        let mut entries = tokio::fs::read_dir(root.join("central"))
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|_| StoreFailure::Unavailable)?
        {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("sqlite") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|value| value.to_str())
                .ok_or(StoreFailure::Unavailable)?;
            let organization =
                OrganizationId::try_from(name.to_owned()).map_err(|_| StoreFailure::Unavailable)?;
            // Organizations open independently: one bad store never blocks the rest.
            if let Err(error) = host.central(&organization).await {
                tracing::warn!(?error, organization = %organization.as_str(), "central organization open failed; continuing other organizations");
            }
        }
        Ok(host)
    }
    #[must_use]
    pub(crate) fn fleet_registry(&self) -> &Arc<NativeFleetRegistry> {
        &self.fleet_registry
    }

    pub async fn central(
        &self,
        organization: &OrganizationId,
    ) -> Result<Arc<WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>>, StoreFailure> {
        let mut orgs = self.orgs.lock().await;
        if let Some(runtime) = orgs.get(organization) {
            return Ok(runtime.clone());
        }
        let clock_handle = ClockHandle(self.clock.clone());
        let ids: Arc<dyn IdSource> = Arc::new(ClockIds::new(clock_handle.clone()));
        let clock: Arc<dyn Clock> = Arc::new(clock_handle);
        let due_batches = Arc::new(fleet_runtime::DueBatchState::default());
        let storage = Arc::new(
            ObjectStorage::new(
                self.root
                    .join("central")
                    .join(format!("{}.sqlite", organization.as_str())),
                Arc::new(fleet_storage_schema::workspace_migrations::central_migrator()),
            )
            .with_post_open_hook(fleet_registry_floor_sync_hook(
                organization.clone(),
                self.fleet_registry.clone(),
                clock.clone(),
                ids.clone(),
            ))
            .with_engine_publication(clock.clone(), fleet_runtime::engine_alarm_decider()),
        );
        #[cfg(feature = "test-support")]
        if let Some(fault) = self
            .pre_open_engine_read_faults
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(organization)
        {
            storage.inject_engine_read_fault(fault);
        }
        let alarm_owner = fleet_engine::AlarmOwner::default();
        let central = WorkspaceRuntime::new(
            FleetRuntime::open(
                organization.clone(),
                storage.clone(),
                self.stores.clone(),
                clock.clone(),
                ids.clone(),
                due_batches,
                Arc::new(crate::native_logging::observe),
            ),
            storage.clone(),
            Arc::new(NativeDirectMessageStore::new(
                storage.clone(),
                clock.clone(),
            )),
        )
        .with_alarm_owner(&alarm_owner)
        .with_alarm_owner_retry()
        .with_pass_yield(|| {
            Box::pin(async {
                tokio::task::yield_now().await;
                Ok(())
            })
        })
        .with_organization_roster_recorder(self.fleet_registry.clone())
        .with_s4a_wake_transactions(Arc::new(NativeS4aWakeTransactions::new(storage.clone(), {
            let registry = self.push_registry.clone();
            let organization = organization.clone();
            Arc::new(move |machine| registry.is_connected(&organization, machine))
        })));
        let central = central.with_s4b_schedule_transactions(Arc::new(
            crate::object_storage::s4b_schedules::NativeScheduleTransactions {
                storage: storage.clone(),
                registry: self.push_registry.clone(),
                organization: organization.clone(),
                clock: self.clock.clone(),
            },
        ));
        let (wakes, waking) = (self.ticket_feed_wakes.clone(), organization.clone());
        let observer: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wakes.wake(&waking));
        let custody = NativeTicketCustody::new(
            storage.clone(),
            self.ticket_keys.clone(),
            self.fleet_registry.clone(),
            observer.clone(),
            organization.clone(),
            clock.clone(),
            ids.clone(),
        );
        let central = central
            .with_ticket_custody(Arc::new(custody))
            .with_revocation_feed_observer(observer);
        let ending_transport = Arc::new(workspace_approval_delivery::NativeApprovalDelivery::new(
            self.push_registry.clone(),
            self.clock.clone(),
        ));
        let sender = self.live_change_wakes.sender(organization);
        let changes = Arc::new(collaboration_central_core::LiveChanges::new(Arc::new(
            move |topics| crate::live_change_wakes::publish(&sender, topics),
        )));
        let central = central.with_live_changes(changes.clone());
        let dispatcher = Arc::new(
            OrganizationLinkDispatcher::new(
                NativeSessionTransactions {
                    storage: storage.clone(),
                },
                NativeSessionTransactions { storage },
                ending_transport.clone(),
                clock.clone(),
                ids,
                fill_session_secret,
                Arc::new(crate::native_logging::observe),
            )
            .with_live_changes(changes)
            .with_remote_create_transport(Arc::new(
                workspace_remote_create::NativeRemoteCreateTransport::new(
                    self.push_registry.clone(),
                    self.clock.clone(),
                ),
            )),
        );
        let central = central.with_person_approval_transactions(dispatcher.clone());
        #[cfg(not(feature = "test-support"))]
        let central = central.with_link_call_dispatcher(dispatcher);
        #[cfg(feature = "test-support")]
        let central = if self.fixture_link_calls {
            central.with_fixture_link_call_dispatcher(dispatcher)
        } else {
            central.with_link_call_dispatcher(dispatcher)
        };
        let central = match &self.sign_in {
            Some(trust) => match trust.for_organization(organization.clone(), clock) {
                Ok(check) => central.with_sign_in_verification(check),
                // The default checker explicitly refuses every offered statement with
                // InvalidConfiguration, at the core observation boundary.
                Err(fleet_signin::organization_authority::InvalidStampTrust) => central,
            },
            None => central,
        };
        let registry = self.push_registry.clone();
        let backlog_registry = registry.clone();
        let backlog_organization = organization.clone();
        let retirement_registry = registry.clone();
        let retirement_organization = organization.clone();
        let organization_key = organization.clone();
        let revocation_registry = self.push_registry.clone();
        let revocation_org = organization.clone();
        let deadline_tasks = self.approval_deadline_tasks.clone();
        let change_observer =
            deadline_tasks.machine_change_observer(self.push_registry.clone(), self.clock.clone());
        let admission_observer = deadline_tasks
            .session_admission_approval_observer(self.push_registry.clone(), self.clock.clone());
        let person_sockets = self.person_sockets.clone();
        let central = Arc::new(
            central
                .with_approval_delivery_completion(Arc::new(move |work| {
                    deadline_tasks.schedule(work)
                }))
                .with_machine_change_notice_observer(change_observer)
                .with_session_admission_approved_observer(admission_observer)
                .with_mail_delivery_observer(Arc::new(move |delivery| {
                    registry.offer(&organization_key, &delivery.machine_id, delivery.message_id);
                }))
                .with_mail_backlog_observer(Arc::new(move |backlog| {
                    backlog_registry.mail_backlog_ready(&backlog_organization, backlog);
                }))
                .with_mail_retirement_observer(Arc::new(move |machine| {
                    retirement_registry
                        .mail_claim_retired(&retirement_organization, machine.machine_id);
                }))
                .with_person_revision_observer(Arc::new(move |revision| {
                    person_sockets.close_affected(&revision);
                }))
                .with_enrollment_invalidation_observer(Arc::new(move |invalidation| {
                    revocation_registry.invalidate_enrollment(&revocation_org, &invalidation);
                })),
        );
        ending_transport.install_runtime(&central);
        Box::pin(central.recover_cold_alarm()).await?;
        self.alarms.lock().await.push(WorkspaceAlarmOwner::start(
            alarm_owner,
            central.clone(),
            self.clock.clone(),
        ));
        orgs.insert(organization.clone(), central.clone());
        Ok(central)
    }
    pub(crate) fn link_clock(&self) -> &dyn RuntimeClock {
        self.clock.as_ref()
    }

    /// Installs the operator's KEK document; until then no ticket is issued and no feed opens.
    pub fn install_ticket_key_document(&self, document: KekDocument) {
        self.ticket_keys.install(document);
    }

    /// Verify a public upgrade without opening the organization runtime or its store.
    pub(crate) async fn verify_public_link_bearer(
        &self,
        route: collaboration_central_core::central_link_gate::CentralLinkRoute,
        token: &str,
        organization: &OrganizationId,
    ) -> Result<
        Arc<dyn collaboration_central_core::organization_authority::SignInVerification>,
        axum::http::StatusCode,
    > {
        use axum::http::StatusCode;
        let trust = self
            .sign_in
            .as_ref()
            .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        let clock: Arc<dyn Clock> = Arc::new(ClockHandle(self.clock.clone()));
        let verification = trust
            .for_link_upgrade(organization.clone(), clock.clone())
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let verified_expires_at_ms = verification
            .verify_public_link(route, token, organization)
            .await?;
        if clock.now().unix_millis() >= verified_expires_at_ms {
            return Err(StatusCode::UNAUTHORIZED);
        }
        Ok(verification)
    }

    pub fn current_time(&self) -> runtime_primitives::SyncTime {
        self.clock.now()
    }

    /// The validated list of 1..=4 comma-separated canonical browser origins,
    /// present only with sign-in trust.
    pub(crate) fn allowed_web_origin(&self) -> Option<&str> {
        self.sign_in
            .as_ref()
            .map(|trust| trust.settings().allowed_web_origin.as_str())
    }

    /// Route a registered RPC to the current socket for this organization machine.
    pub async fn call_machine<R: MacLinkRpc>(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        request: Envelope<R::Target, R::Request>,
    ) -> MacCallResult<R> {
        let target = request.target.clone();
        let call = R::request(request);
        if matches!(
            call,
            central_link_protocol::MacCall::DeliverEnding(_)
                | central_link_protocol::MacCall::ApprovalNotice(_)
        ) {
            return Err(CallFailure::NeverReached);
        }
        self.call_raw_machine::<R>(organization, machine, &target, call)
            .await
    }

    async fn call_raw_machine<R: MacLinkRpc>(
        &self,
        organization: &OrganizationId,
        machine: &MachineId,
        target: &R::Target,
        call: central_link_protocol::MacCall,
    ) -> MacCallResult<R> {
        if matches!(
            call,
            central_link_protocol::MacCall::SessionAdmissionApproved(_)
                | central_link_protocol::MacCall::MachineChangeNotice(_)
        ) {
            return Err(CallFailure::NeverReached);
        }
        let deadline = self.clock.monotonic_now().after(TYPED_LINK_CALL_TIMEOUT);
        let address = MacCallAddress::from(&call);
        let addressed_organization = address.organization_id().unwrap_or(organization);
        if addressed_organization != organization || address.machine_id() != machine {
            return Err(CallFailure::NeverReached);
        }
        let correlation = FreshCorrelationId::mint_at(self.clock.now().unix_millis());
        let pending =
            self.push_registry
                .queue_call(organization, correlation, call, address, deadline)?;
        finish_mac_call::<R>(target, pending.wait(self.clock.as_ref()).await?)
    }

    pub(crate) fn after_http_flush(
        self: &Arc<Self>,
        organization: OrganizationId,
        after: fleet_engine::AfterReply,
    ) {
        let host = self.clone();
        self.approval_deadline_tasks.schedule(Box::pin(async move {
            let runtime = host.orgs.lock().await.get(&organization).cloned();
            if let Some(runtime) = runtime {
                runtime.reply_accepted(after).await;
            }
        }));
    }

    pub(crate) fn after_write(
        &self,
        runtime: &Arc<WorkspaceRuntime<ObjectStorage, TokioWorkspaceStores>>,
        after: Option<fleet_engine::AfterReply>,
    ) {
        let Some(after) = after else { return };
        let runtime = runtime.clone();
        self.approval_deadline_tasks.schedule(Box::pin(async move {
            runtime.reply_accepted(after).await;
        }));
    }

    pub async fn request(
        &self,
        caller: &WorkspaceCaller,
        request: WorkspaceRequest,
    ) -> Result<WorkspaceReply, StoreFailure> {
        let runtime = self.central(caller.organization_id()).await?;
        let reply = runtime.request_answer(caller, request).await;
        self.after_write(&runtime, reply.after_reply);
        reply.answer
    }
    pub async fn request_central(
        &self,
        caller: &WorkspaceCaller,
        request: CentralMailRequest,
    ) -> Result<CentralMailResult, StoreFailure> {
        let runtime = self.central(caller.organization_id()).await?;
        let reply = runtime.request_central_answer(caller, request).await;
        self.after_write(&runtime, reply.after_reply);
        reply.answer
    }
    pub async fn signin_live_organizations(&self) -> Vec<OrganizationId> {
        self.orgs.lock().await.keys().cloned().collect()
    }

    pub async fn close(&self) {
        let alarms = std::mem::take(&mut *self.alarms.lock().await);
        for alarm in alarms {
            alarm.close().await;
        }
        self.approval_deadline_tasks.close().await;
        for runtime in self.orgs.lock().await.values() {
            runtime.runtime().statement_host().close().await;
        }
        for store in self.stores.stores.lock().await.values() {
            store.close().await;
        }
        self.fleet_registry.close().await;
    }
}
