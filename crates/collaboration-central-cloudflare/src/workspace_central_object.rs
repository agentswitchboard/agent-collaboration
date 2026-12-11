//! Org-scoped central: shared core over a statement-only DO adapter, no Fleet engine.
use crate::workspace_approval_transactions::WorkerApprovalTransactions;
use crate::workspace_session_transactions::{WorkerSessionTransactions, fill_session_secret};
use crate::{
    object_location::ObjectAddress,
    sign_in_trust::{CloudflareSignInTrust, CloudflareSignInTrustLoad},
    statement_store::{self, AlarmPolicy},
    worker_clock::WorkspaceClock,
};
use central_link_call_composition::OrganizationLinkDispatcher;
use central_storage::{BatchOutcome, StoreCall, StoreFailure, StoreReply};
use collaboration_central_core::WorkspaceRuntime;
use fleet_contracts::{WorkspaceRequest, WorkspaceResponse, WorkspaceServiceProtocol};
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::{CallFailure, Envelope, Transport};
use fleet_runtime::{ClockIds, FleetRuntime};
use fleet_runtime_ports::WorkspaceStores;
use futures_util::lock::Mutex;
use sqlx_durable_object::DoConnection;
use std::sync::Arc;
use worker::{
    DurableObject, Env, Request, Response, Result, State, durable_object,
    send::{SendFuture, SendWrapper},
    wasm_bindgen,
};

#[path = "workspace_central_statements.rs"]
mod central_statements;
use central_statements::CentralStatements;

#[derive(Clone)]
struct WorkspaceTransport {
    env: Arc<SendWrapper<Env>>,
    #[cfg(feature = "test-support")]
    lose_read: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(feature = "test-support")]
    legacy_workspace_calls: Arc<std::sync::atomic::AtomicUsize>,
}
impl WorkspaceStores for WorkspaceTransport {
    fn call_workspace(
        &self,
        id: &workspace_model::WorkspaceId,
        call: StoreCall,
    ) -> impl std::future::Future<Output = std::result::Result<StoreReply, StoreFailure>> + Send
    {
        let id = id.clone();
        SendFuture::new(async move {
            #[cfg(feature = "test-support")]
            self.legacy_workspace_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            #[cfg(feature = "test-support")]
            let is_read = matches!(&call, StoreCall::Read(_));
            let answer = crate::cloudflare_transport::call_store(&self.env, id, call.into()).await;
            #[cfg(feature = "test-support")]
            if is_read
                && self
                    .lose_read
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(StoreFailure::AnswerLost);
            }
            answer
        })
    }
}
impl Transport<WorkspaceServiceProtocol> for WorkspaceTransport {
    fn exchange(
        &self,
        request: Envelope<workspace_ids::WorkspaceId, WorkspaceRequest>,
    ) -> impl std::future::Future<
        Output = std::result::Result<
            Envelope<workspace_ids::WorkspaceId, WorkspaceResponse>,
            CallFailure,
        >,
    > + Send {
        SendFuture::new(async move {
            let answer = crate::cloudflare_transport::workspace_exchange(
                &self.env,
                request.target.clone(),
                "/workspace-rpc",
                &request,
                None,
            )
            .await;
            #[cfg(feature = "test-support")]
            if self
                .lose_read
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                return Err(CallFailure::AnswerLost);
            }
            answer
        })
    }
}

type OrgRuntime = WorkspaceRuntime<CentralStatements, WorkspaceTransport>;
#[durable_object]
pub struct CentralObject {
    state: Arc<SendWrapper<State>>,
    env: Env,
    connection: DoConnection,
    custody_tx_gate: Arc<Mutex<()>>,
    ticket_feeds: Arc<workspace_ticket_feeds::WorkerTicketFeeds>,
    kek_floor_synced: Mutex<bool>,
    runtime: Mutex<Option<Arc<OrgRuntime>>>,
    clock: WorkspaceClock,
    link_ids: Arc<ClockIds<WorkspaceClock>>,
    pending_mac_calls: workspace_pending_mac_calls::PendingMacCalls,
    due_batches: Arc<fleet_runtime::DueBatchState>,
    mail_retirements: Arc<std::sync::Mutex<std::collections::BTreeSet<workspace_ids::MachineId>>>,
    mail_backlogs: Arc<
        std::sync::Mutex<
            std::collections::BTreeSet<collaboration_central_core::MovedSessionBacklog>,
        >,
    >,
    mail_pushes: Arc<std::sync::Mutex<Vec<fleet_contracts::MailDeliveryReady>>>,
    mail_offers: workspace_machine_link_io::WorkerMailOffers,
    #[cfg(feature = "test-support")]
    controls: workspace_cases::Controls,
    #[cfg(feature = "test-support")]
    witnesses: workspace_link_witness::PendingWitnesses,
    #[cfg(feature = "test-support")]
    launcher_clock_sampled: Mutex<bool>,
}
impl CentralObject {
    fn check_physical_organization(&self, organization: &OrganizationId) -> Result<()> {
        if self
            .env
            .durable_object("CENTRAL")?
            .id_from_name(organization.as_str())?
            .to_string()
            != self.state.id().to_string()
        {
            return Err(worker::Error::RustError("wrong physical org".to_owned()));
        }
        Ok(())
    }

    fn statement_host(&self) -> Arc<CentralStatements> {
        let connection = DoConnection::new(self.state.storage());
        #[cfg(feature = "test-support")]
        let connection = {
            let observations = self.controls.workspace_page_reads.clone();
            let retired_observations = self.controls.retired_page_reads.clone();
            let mark_guard_observations = self.controls.direct_mark_guard_reads.clone();
            connection.with_fetch_observer(move |sql, rows_read| {
                if sql
                    == include_str!(
                        "../../fleet-workspace-directory/src/queries/read_workspace_page.sql"
                    )
                    && let Some(armed) = observations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_mut()
                {
                    armed.push(rows_read);
                }
                if sql == include_str!("../../fleet-mail/src/queries/read_due_mark_guard.sql")
                    && let Some(armed) = mark_guard_observations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_mut()
                {
                    armed.push(rows_read);
                }
                if fleet_engine::is_retired_attempt_page_sql(sql)
                    && let Some(armed) = retired_observations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_mut()
                {
                    armed.push(rows_read);
                }
            })
        };
        Arc::new(CentralStatements {
            #[cfg(feature = "test-support")]
            faults: self.controls.faults.clone(),
            #[cfg(feature = "test-support")]
            zero_next_write_alarm: self.controls.zero_next_write_alarm.clone(),
            #[cfg(feature = "test-support")]
            witness_env: SendWrapper::new(self.env.clone()),
            #[cfg(feature = "test-support")]
            witnesses: self.witnesses.clone(),
            #[cfg(feature = "test-support")]
            crash_cut: self.controls.store_crash_cut.clone(),
            connection: Arc::new(SendWrapper::new(connection)),
            state: self.state.clone(),
            clock: self.clock.clone(),
            decide_alarm: fleet_runtime::engine_alarm_decider(self.due_batches.clone()),
        })
    }
    async fn migrate(&self) -> std::result::Result<(), StoreFailure> {
        statement_store::migrate(
            &self.connection,
            Arc::new(fleet_storage_schema::workspace_migrations::central_migrator()),
        )
        .await
        .map_err(|_| StoreFailure::Unavailable)
    }

    pub(crate) fn custody_store(&self) -> crate::kek_ledger_object::DoStatementStore<'_> {
        crate::kek_ledger_object::DoStatementStore::with_gate(
            &self.connection,
            &self.custody_tx_gate,
        )
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn custody_tx_gate(&self) -> &Mutex<()> {
        &self.custody_tx_gate
    }

    /// Runs once per Durable Object cold open or reopen right after migrations,
    /// establishing or raising `org_kek_commit_floor` from `KEK_LEDGER` before
    /// any read, seal, or custody operation executes (Track 1 v5 §4.6).
    async fn ensure_kek_floor_synced(&self) -> std::result::Result<(), StoreFailure> {
        let mut synced = self.kek_floor_synced.lock().await;
        if *synced {
            return Ok(());
        }
        let store = self.custody_store();
        let ledger = crate::kek_ledger_object::WorkerKekLedger::new(self.env.clone());
        collaboration_central_core::org_kek_fence::sync_org_floor_from_ledger(
            &store,
            &ledger,
            &self.clock,
            &*self.link_ids,
        )
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
        *synced = true;
        Ok(())
    }
    async fn runtime(&self, organization: OrganizationId) -> Result<Arc<OrgRuntime>> {
        self.runtime_checked(organization, ColdAlarmStart::RecoverOverdueWakes)
            .await
            .map_err(|error| worker::Error::RustError(error.to_string()))
    }
    async fn runtime_checked(
        &self,
        organization: OrganizationId,
        startup: ColdAlarmStart,
    ) -> std::result::Result<Arc<OrgRuntime>, StoreFailure> {
        let mut initialized = self.runtime.lock().await;
        if let Some(runtime) = initialized.as_ref() {
            return Ok(runtime.clone());
        }
        self.migrate().await?;
        self.ensure_kek_floor_synced().await?;
        let host = self.statement_host();
        let clock: Arc<dyn fleet_runtime_ports::Clock> = Arc::new(self.clock.clone());
        let schedule_transactions = Arc::new(s4b_schedules::WorkerScheduleTransactions::new(
            host.clone(),
            self.pending_mac_calls.clone(),
        ));
        let central = WorkspaceRuntime::new(
            FleetRuntime::open(
                organization.clone(),
                host.clone(),
                WorkspaceTransport {
                    env: Arc::new(SendWrapper::new(self.env.clone())),
                    #[cfg(feature = "test-support")]
                    lose_read: self.controls.lose_read.clone(),
                    #[cfg(feature = "test-support")]
                    legacy_workspace_calls: self.controls.legacy_workspace_calls.clone(),
                },
                clock.clone(),
                self.link_ids.clone(),
                self.due_batches.clone(),
                Arc::new(crate::signin_observation::observe_signin),
            ),
            host.clone(),
            host.clone(),
        )
        .with_s4a_wake_transactions(host.clone())
        .with_s4b_schedule_transactions(schedule_transactions.clone());
        let ending_transport = Arc::new(
            workspace_typed_link::approval_delivery::WorkerApprovalDelivery::new(
                self.state.clone(),
                self.clock.clone(),
                self.pending_mac_calls.clone(),
            ),
        );
        let remote_create_transport =
            Arc::new(workspace_remote_create::WorkerRemoteCreateTransport::new(
                host.clone(),
                self.pending_mac_calls.clone(),
            ));
        let dispatcher = Arc::new(
            OrganizationLinkDispatcher::new(
                WorkerSessionTransactions {
                    connection: host.connection.clone(),
                    #[cfg(feature = "test-support")]
                    fail_registered_session_reply: self
                        .controls
                        .fail_registered_session_reply
                        .clone(),
                },
                WorkerApprovalTransactions {
                    connection: host.connection.clone(),
                    state: self.state.clone(),
                    clock: self.clock.clone(),
                    decide_alarm: host.decide_alarm.clone(),
                    #[cfg(feature = "test-support")]
                    fail_after_write: self.controls.fail_approval_after_write.clone(),
                    #[cfg(feature = "test-support")]
                    approval_write_probe: self.controls.approval_write_probe.clone(),
                },
                ending_transport.clone(),
                clock.clone(),
                self.link_ids.clone(),
                fill_session_secret,
            )
            .with_remote_create_transport(remote_create_transport.clone()),
        );
        let central = central.with_person_approval_transactions(dispatcher.clone());
        #[cfg(not(feature = "test-support"))]
        let central = central.with_link_call_dispatcher(dispatcher);
        #[cfg(feature = "test-support")]
        let central = if self
            .env
            .var("TEST_SUPPORT_LINK_CALLS")
            .is_ok_and(|mode| mode.to_string() == "legacy")
        {
            central.with_fixture_link_call_dispatcher(dispatcher)
        } else {
            central.with_link_call_dispatcher(dispatcher)
        };
        let central = central
            .with_ticket_custody(Arc::new(self.ticket_custody(organization.clone())))
            .with_revocation_feed_observer(self.ticket_feeds.observer());
        let central = match CloudflareSignInTrust::from_env(&self.env, organization, clock) {
            CloudflareSignInTrustLoad::NotConfigured => central,
            CloudflareSignInTrustLoad::Ready(check) => central.with_sign_in_verification(check),
            CloudflareSignInTrustLoad::ConfiguredButUnavailable(check) => {
                central.with_sign_in_verification(Arc::new(check))
            }
        };
        let mail_pushes = self.mail_pushes.clone();
        let mail_backlogs = self.mail_backlogs.clone();
        let mail_retirements = self.mail_retirements.clone();
        let state_for_revocation = self.state.clone();
        let calls_for_revocation = self.pending_mac_calls.clone();
        let state_for_person_revision = self.state.clone();
        let calls_for_person_revision = self.pending_mac_calls.clone();
        let deadline_state = self.state.clone();
        let central = Arc::new(
            central
                .with_approval_delivery_completion(Arc::new(move |work| {
                    deadline_state.wait_until(work)
                }))
                .with_mail_delivery_observer(Arc::new(move |message| {
                    mail_pushes
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(message);
                }))
                .with_mail_backlog_observer(Arc::new(move |backlog| {
                    mail_backlogs
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(backlog);
                }))
                .with_mail_retirement_observer(Arc::new(move |machine| {
                    mail_retirements
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(machine.machine_id);
                }))
                .with_person_revision_observer(Arc::new(move |revision| {
                    workspace_person_socket::close_affected(
                        &state_for_person_revision,
                        &calls_for_person_revision,
                        &revision,
                    );
                }))
                .with_enrollment_invalidation_observer(Arc::new(move |invalidation| {
                    workspace_machine_link::close_enrollment_sockets(
                        &state_for_revocation,
                        &calls_for_revocation,
                        &invalidation,
                        None,
                    );
                })),
        );
        ending_transport.install_runtime(&central);
        schedule_transactions.install_runtime(&central);
        remote_create_transport.install_runtime(&central);
        self.ticket_feeds.install_runtime(&central);
        workspace_ticket_feeds::close_marked_after_cold_start(&self.state, &self.pending_mac_calls);
        match startup {
            ColdAlarmStart::DriveFollows => central.recompute_alarm().await?,
            ColdAlarmStart::RecoverOverdueWakes => Box::pin(central.recover_cold_alarm()).await?,
        }
        *initialized = Some(central.clone());
        Ok(central)
    }

    fn ticket_custody(
        &self,
        organization: OrganizationId,
    ) -> crate::worker_ticket_custody::WorkerTicketCustody {
        use crate::worker_ticket_custody::{KekSource, WorkerTicketCustody};
        let keks = KekSource {
            env: Arc::new(SendWrapper::new(self.env.clone())),
            #[cfg(feature = "test-support")]
            test_override: SendWrapper::new(self.controls.ticket_custody.kek_doc_override()),
        };
        WorkerTicketCustody::new(
            DoConnection::new(self.state.storage()),
            self.custody_tx_gate.clone(),
            keks,
            organization,
            self.clock.clone(),
            self.link_ids.clone(),
        )
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn env_ref(&self) -> &Env {
        &self.env
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn connection_ref(&self) -> &DoConnection {
        &self.connection
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn clock_ref(&self) -> &WorkspaceClock {
        &self.clock
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn link_ids_ref(&self) -> &ClockIds<WorkspaceClock> {
        &self.link_ids
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn ticket_custody_state(
        &self,
    ) -> &crate::ticket_custody_cases::TicketCustodyTestState {
        &self.controls.ticket_custody
    }

    async fn handle_internal_kek_rotation(
        &self,
        organization: OrganizationId,
        mut request: Request,
    ) -> Result<Response> {
        use crate::kek_ledger_object::{WorkerKekLedger, load_kek_document_from_env};
        use crate::runtime_crypto::{WorkerMlDsa65, WorkerSeedKeyWrap};
        use collaboration_central_core::org_kek_fence::{
            install_org_commit_floor, rewrap_org_signing_keys, sync_org_floor_from_ledger,
        };
        use collaboration_central_core::ticket_key_envelope::KekId;

        if request.method() != worker::Method::Post {
            return Response::error("expected POST", 405);
        }
        let store = self.custody_store();
        let ledger = WorkerKekLedger::new(self.env.clone());
        match request.path().as_str() {
            "/internal/kek-rotation/sync-floor" => {
                let res =
                    sync_org_floor_from_ledger(&store, &ledger, &self.clock, &*self.link_ids).await;
                Response::from_json(&res)
            }
            "/internal/kek-rotation/install-floor" => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    target_generation: u32,
                }
                let body: Body = request.json().await?;
                let res = install_org_commit_floor(
                    &store,
                    body.target_generation,
                    &self.clock,
                    &*self.link_ids,
                )
                .await;
                Response::from_json(&res)
            }
            "/internal/kek-rotation/rewrap" => {
                #[derive(serde::Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Body {
                    old_kek_id: String,
                }
                let body: Body = request.json().await?;
                let old_kek_id = KekId::parse(&body.old_kek_id)
                    .map_err(|err| worker::Error::RustError(err.to_string()))?;
                let keks = load_kek_document_from_env(&self.env)
                    .map_err(|err| worker::Error::RustError(err.to_string()))?;
                let res = rewrap_org_signing_keys(
                    &store,
                    &ledger,
                    &WorkerMlDsa65,
                    &WorkerSeedKeyWrap,
                    &keks,
                    &organization,
                    &old_kek_id,
                    &self.clock,
                )
                .await;
                Response::from_json(&res)
            }
            _ => Response::error("unknown internal kek rotation route", 404),
        }
    }
}
impl DurableObject for CentralObject {
    fn new(state: State, env: Env) -> Self {
        if let Ok(heartbeat) = worker::WebSocketRequestResponsePair::new("ping", "pong") {
            state.set_websocket_auto_response(&heartbeat);
        }
        let clock = WorkspaceClock::default();
        let connection = DoConnection::new(state.storage());
        let state = Arc::new(SendWrapper::new(state));
        let pending_mac_calls = workspace_pending_mac_calls::PendingMacCalls::default();
        Self {
            connection,
            custody_tx_gate: Arc::new(Mutex::new(())),
            ticket_feeds: workspace_ticket_feeds::WorkerTicketFeeds::new(
                state.clone(),
                pending_mac_calls.clone(),
            ),
            kek_floor_synced: Mutex::new(false),
            state,
            env,
            runtime: Mutex::new(None),
            link_ids: Arc::new(ClockIds::new(clock.clone())),
            clock,
            pending_mac_calls,
            due_batches: Arc::new(fleet_runtime::DueBatchState::default()),
            mail_pushes: Default::default(),
            mail_backlogs: Default::default(),
            mail_retirements: Default::default(),
            mail_offers: Default::default(),
            #[cfg(feature = "test-support")]
            controls: workspace_cases::Controls::default(),
            #[cfg(feature = "test-support")]
            witnesses: workspace_link_witness::PendingWitnesses::default(),
            #[cfg(feature = "test-support")]
            launcher_clock_sampled: Mutex::new(false),
        }
    }
    async fn fetch(&self, request: Request) -> Result<Response> {
        let address = request
            .headers()
            .get("x-central-object-address")?
            .ok_or_else(|| worker::Error::RustError("central address missing".to_owned()))?;
        let ObjectAddress::Central(organization) = serde_json::from_str(&address)? else {
            return Response::error("wrong object kind", 400);
        };
        self.check_physical_organization(&organization)?;
        let path = request.path();
        let is_signin = crate::organization_signin_link::is_signin_path(&path);
        let is_internal_kek_rotation = path.starts_with("/internal/kek-rotation/");
        use central_link_protocol::mcp_control_plane_rpc::{
            MCP_PORTAL_ROUTE, PRIVATE_MCP_PORTAL_ENTRY,
        };
        let is_mcp_portal = path == MCP_PORTAL_ROUTE;
        if is_mcp_portal && !has_entry(&request, PRIVATE_MCP_PORTAL_ENTRY)? {
            return Response::empty().map(|response| response.with_status(403));
        }
        use crate::workspace_link_entry::{PUBLIC_WS_ENTRY, link_route};
        let upgrade_route = link_route(&path);
        if (is_signin || is_internal_kek_rotation)
            && !has_entry(
                &request,
                crate::organization_signin_link::PRIVATE_SIGNIN_ENTRY,
            )?
        {
            return Response::empty().map(|response| response.with_status(404));
        }
        if let Some((_, target)) = &upgrade_route
            && (!has_entry(&request, PUBLIC_WS_ENTRY)? || target.as_ref() != Ok(&organization))
        {
            return Response::empty().map(|response| response.with_status(403));
        }
        #[cfg(feature = "test-support")]
        {
            signin_launcher_controls::sample_clock(self, &organization).await?;
            if request.path() == "/test/raw-signin-observe" {
                return signin_launcher_controls::observe(self, &organization).await;
            }
            if request.path().starts_with("/test/raw-") {
                return workspace_cases::raw_control(self, request).await;
            }
        }
        if workspace_typed_link::is_mac_call_path(&path) {
            return self.handle_mac_call(request, organization).await;
        }
        self.migrate()
            .await
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        if self.ensure_kek_floor_synced().await.is_err() {
            return Response::error("kek floor sync unavailable", 503);
        }
        let identity =
            collaboration_central_core::read_central_organization(self.statement_host().as_ref())
                .await
                .map_err(|error| worker::Error::RustError(error.to_string()))?;
        if matches!(identity, collaboration_central_core::CentralOrganizationIdentity::Stamped { organization_id } if organization_id != organization)
        {
            if is_signin {
                return Response::empty().map(|response| response.with_status(503));
            }
            return Response::error("central organization mismatch", 403);
        }
        #[cfg(feature = "test-support")]
        if request
            .path()
            .starts_with(crate::ticket_custody_cases::CENTRAL_TICKET_CUSTODY_PREFIX)
        {
            return crate::ticket_custody_cases::handle_central(self, organization, request).await;
        }
        #[cfg(feature = "test-support")]
        if request.path().starts_with("/test/") {
            return workspace_cases::control(self, organization, request).await;
        }
        if is_internal_kek_rotation {
            return self
                .handle_internal_kek_rotation(organization, request)
                .await;
        }
        if is_mcp_portal {
            return self.handle_mcp_portal(organization, request).await;
        }
        if is_signin {
            let runtime = match self
                .runtime_checked(organization, ColdAlarmStart::RecoverOverdueWakes)
                .await
            {
                Ok(runtime) => runtime,
                Err(_) => return Response::empty().map(|response| response.with_status(503)),
            };
            let request: worker::HttpRequest = request.try_into()?;
            let (parts, body) = request.into_parts();
            let body = match crate::http_body::complete(body).await? {
                crate::http_body::BodyCompletion::Complete(body) => body,
                crate::http_body::BodyCompletion::OverLimit => {
                    return crate::http_body::over_limit();
                }
            };
            use tower_service::Service;
            let response = collaboration_central_core::organization_signin_router(runtime.clone())
                .call(http::Request::from_parts(parts, body))
                .await?;
            self.flush_ready_mail(&runtime).await;
            return response.try_into();
        }
        if let Some((route, _)) = upgrade_route {
            return match route.client_type() {
                Some(client) => {
                    self.upgrade_person_socket(organization, client, &request)
                        .await
                }
                None => self.upgrade_machine_link(organization, &request).await,
            };
        }
        Response::error("unknown central route", 404)
    }

    async fn websocket_message(
        &self,
        socket: worker::WebSocket,
        message: worker::WebSocketIncomingMessage,
    ) -> Result<()> {
        if workspace_person_socket::is_person_socket(&self.state, &socket)? {
            self.handle_person_socket(socket, message).await
        } else {
            self.handle_machine_message(socket, message).await
        }
    }
    async fn websocket_close(
        &self,
        socket: worker::WebSocket,
        _code: usize,
        _reason: String,
        _was_clean: bool,
    ) -> Result<()> {
        self.close_machine_link(&socket, 1000, Some("closed"))
    }
    async fn websocket_error(
        &self,
        socket: worker::WebSocket,
        _error: worker::Error,
    ) -> Result<()> {
        self.close_machine_link(&socket, 1011, Some("link error"))
    }

    async fn alarm(&self) -> Result<Response> {
        self.drive_workspace_alarm().await
    }
}

/// Whether the request was built by the entry that owns its route.
fn has_entry(request: &Request, entry: &str) -> Result<bool> {
    Ok(request
        .headers()
        .get(crate::workspace_link_entry::ENTRY_HEADER)?
        .is_some_and(|value| value == entry))
}

#[cfg(feature = "test-support")]
#[path = "workspace_cases.rs"]
pub(crate) mod workspace_cases;

#[cfg(feature = "test-support")]
#[path = "signin_launcher_controls.rs"]
mod signin_launcher_controls;

#[path = "workspace_machine_link.rs"]
mod workspace_machine_link;

#[path = "workspace_machine_link_io.rs"]
mod workspace_machine_link_io;
#[path = "workspace_mcp_portal.rs"]
mod workspace_mcp_portal;

#[path = "workspace_pending_mac_calls.rs"]
mod workspace_pending_mac_calls;

#[path = "workspace_socket_attachment.rs"]
mod workspace_socket_attachment;

#[path = "workspace_typed_link.rs"]
pub(crate) mod workspace_typed_link;

#[cfg(feature = "test-support")]
#[path = "workspace_link_witness.rs"]
mod workspace_link_witness;

#[path = "workspace_alarm_decision.rs"]
mod workspace_alarm_decision;

#[path = "workspace_stamp_store.rs"]
mod stamp_store;

#[path = "workspace_direct_mail.rs"]
mod direct_mail;

#[path = "workspace_s4a_wakes.rs"]
mod s4a_wakes;

#[path = "workspace_s4b_schedules.rs"]
mod s4b_schedules;

#[path = "workspace_remote_create.rs"]
mod workspace_remote_create;

#[path = "workspace_alarm_owner.rs"]
mod workspace_alarm_owner;
#[cfg(feature = "test-support")]
use workspace_alarm_owner::AlarmFailure;
use workspace_alarm_owner::ColdAlarmStart;

#[path = "workspace_link_text.rs"]
mod workspace_link_text;

#[path = "workspace_person_socket.rs"]
mod workspace_person_socket;

#[path = "workspace_ticket_feeds.rs"]
mod workspace_ticket_feeds;
