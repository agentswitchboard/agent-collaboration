use super::ManagedDoorSaves;
use super::harness_connection::{AccountDoorStarter, ApprovalInstaller, ProfileLaunch};
use super::{
    ConnectionShutdown, ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, OperationId, ProviderOperationEffect, RuntimeBinding,
    SessionRef, failure,
};
use codex_router_antigravity_pool::{
    AccountSlotTable, AntigravityAccountPool, DispatchLease, ModelFamily, PoolError,
};
use futures_util::future::BoxFuture;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    self as ports, CreateSeat, Door, DoorBuilder, DoorProfile, DoorResult, EndpointAttachments,
    EndpointDoorPoolPort, EndpointPromptFence, apply_attachments_to_door,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

pub(super) type DoorTable = AccountSlotTable<RuntimeBinding, EndpointAttachments>;
pub(super) struct ManagedDoors {
    topology: EndpointTopology,
    saves: Arc<ManagedDoorSaves>,
    approvals: ApprovalInstaller,
    store: Arc<dyn super::SessionStore>,
}
enum EndpointTopology {
    MultiAccount {
        pool: Arc<AntigravityAccountPool>,
        starter: Arc<dyn AccountDoorStarter>,
        table: Arc<DoorTable>,
        join_failed: Arc<AtomicBool>,
        exit_watchers: TaskTracker,
    },
}

impl ManagedDoors {
    pub(super) fn new(
        door: Door,
        profile: ProfileLaunch,
        approvals: ApprovalInstaller,
        store: Arc<dyn super::SessionStore>,
    ) -> Result<Self, &'static str> {
        let saves = Arc::new(ManagedDoorSaves::default());
        let topology = {
            let join_failed = Arc::new(AtomicBool::new(false));
            let failed = join_failed.clone();
            let saves = saves.clone();
            let table = Arc::new(DoorTable::new(
                profile.pool.clone(),
                EndpointAttachments::default(),
                apply_attachments_to_door,
                move |door| {
                    let failed = failed.clone();
                    let saves = saves.clone();
                    async move {
                        saves.retire(door, &failed).await;
                    }
                },
            ));
            EndpointTopology::MultiAccount {
                pool: profile.pool.clone(),
                starter: profile.starter.clone(),
                table,
                join_failed,
                exit_watchers: TaskTracker::new(),
            }
        };
        let pool = Self {
            topology,
            saves,
            approvals,
            store,
        };
        pool.install_boot(door, &profile)?;
        Ok(pool)
    }
    pub(super) fn pool(&self) -> &Arc<AntigravityAccountPool> {
        match &self.topology {
            EndpointTopology::MultiAccount { pool, .. } => pool,
        }
    }
    pub(super) fn table(&self) -> Option<&Arc<DoorTable>> {
        match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => Some(table),
        }
    }
    pub(super) fn is_active(&self) -> bool {
        match &self.topology {
            EndpointTopology::MultiAccount { pool, .. } => !pool.is_endpoint_retired(),
        }
    }
    pub(super) fn live_doors(&self) -> Vec<Arc<RuntimeBinding>> {
        let mut doors = match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.live_doors(),
        };
        doors.retain(|d| !d.retirement.is_cancelled());
        doors
    }
    pub(super) fn install_attachment(&self, record: impl FnOnce(&mut EndpointAttachments)) {
        match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.install_attachment(record),
        }
    }
    fn with_hooks<T>(&self, read: impl FnOnce(&EndpointAttachments) -> T) -> T {
        match &self.topology {
            EndpointTopology::MultiAccount { table, .. } => table.with_hooks(read),
        }
    }
    async fn finish_agent_work(&self) -> ConnectionShutdown {
        self.saves.begin_endpoint_stop();
        match &self.topology {
            EndpointTopology::MultiAccount {
                table,
                join_failed,
                exit_watchers,
                ..
            } => {
                table.shutdown().await;
                exit_watchers.close();
                exit_watchers.wait().await;
                if join_failed.load(Ordering::Acquire) {
                    super::ConnectionShutdown::OwnerFailedToJoin
                } else {
                    super::ConnectionShutdown::Stopped
                }
            }
        }
    }

    async fn ensure_session_pin(&self, target: &SessionRef) -> Result<Option<Uuid>, PoolError> {
        let pool = self.pool();
        let session = String::from(target.session_id.clone());
        if let Ok(id) = pool.pin(&session) {
            return Ok(Some(id));
        }
        let id = self
            .store
            .lock()
            .await
            .session_record(target)
            .await
            .map_err(|_| PoolError::Unavailable)?
            .and_then(|row| row.antigravity_account_id)
            .ok_or(PoolError::Unavailable)?;
        pool.record_pin(session, id)?;
        Ok(Some(id))
    }
}

#[expect(
    irrefutable_let_patterns,
    reason = "The Antigravity startup guards match the sole remaining endpoint topology."
)]
#[path = "account_door_startup.rs"]
mod account_door_startup;

impl ManagedDoors {
    fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.pool()
            .pin(&String::from(target.session_id.clone()))
            .ok()
    }
}

impl EndpointDoorPoolPort for ManagedDoors {
    fn is_active(&self) -> bool {
        self.is_active()
    }
    fn retired_message(&self) -> String {
        PoolError::EndpointRetired.to_string()
    }
    fn live_doors(&self) -> Vec<Door> {
        self.live_doors()
    }
    fn for_session(&self, target: &SessionRef) -> Option<Door> {
        self.table()?.get(self.pin(target)?)
    }
    fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.pin(target)
    }
    fn install_attachment(&self, record: Box<dyn FnOnce(&mut EndpointAttachments) + '_>) {
        self.install_attachment(record)
    }
    fn attachments(&self) -> EndpointAttachments {
        self.with_hooks(Clone::clone)
    }
    fn finish_agent_work(&self) -> BoxFuture<'_, ConnectionShutdown> {
        Box::pin(self.finish_agent_work())
    }
    fn finish_saves<'a>(&'a self, stop_now: &'a CancellationToken) -> BoxFuture<'a, ()> {
        Box::pin(self.saves.finish_saves(stop_now))
    }
    fn select<'a>(
        &'a self,
        builder: DoorBuilder,
        model: Option<&'a str>,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<CreateSeat<'a>>> {
        Box::pin(async move {
            let pool = self.pool();
            let guard = pool
                .select_and_reserve_waiting(
                    ModelFamily::for_model(model),
                    codex_router_antigravity_pool::DEFAULT_CREATE_WAIT_BUDGET,
                )
                .await
                .map_err(|e| pool_failure(e, operation, None))?;
            let reserved = Arc::new(crate::session_authority_adapters::PoolReservation(guard));
            let pending = reserved.clone();
            let operation = operation.clone();
            Ok(CreateSeat::Reserved {
                reservation: reserved,
                start: Box::pin(async move {
                    self.account_door(builder, pending.0.id(), &pending.0.lease)
                        .await
                        .map_err(|e| pool_failure(e, &operation, None))
                }),
            })
        })
    }
    fn fork_worker<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
        account: Option<Uuid>,
    ) -> BoxFuture<'a, DoorResult<(Door, Option<ports::DispatchLease>)>> {
        Box::pin(async move {
            let refusal = |error| pool_failure(error, operation, Some(target.clone()));
            let id = account.ok_or_else(|| refusal(PoolError::Unavailable))?;
            let pool = self.pool();
            let lease = pool.dispatch_lease(id).await.map_err(refusal)?;
            let door = self
                .account_door(builder, id, &lease)
                .await
                .map_err(refusal)?;
            Ok((
                door,
                Some(Box::new(Lease { _lease: lease }) as ports::DispatchLease),
            ))
        })
    }
    fn passive<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Option<(Door, Option<ports::DispatchLease>)>> {
        Box::pin(async move {
            let id = self.pin(target)?;
            let table = self.table()?;
            let (revision, epoch, _) = table.passive_live_door(id)?;
            let lease = self
                .pool()
                .try_live_dispatch_lease(id, revision)
                .await
                .ok()?;
            let (current, active, door) = table.passive_live_door(id)?;
            (epoch == active && current == revision && !door.retirement.is_cancelled()).then_some((
                door,
                Some(Box::new(Lease { _lease: lease }) as ports::DispatchLease),
            ))
        })
    }
    fn ensure_session_pin<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Option<Uuid>, String>> {
        Box::pin(async move {
            self.ensure_session_pin(target)
                .await
                .map_err(|e| e.to_string())
        })
    }
    fn hydrate<'a>(
        &'a self,
        target: &'a SessionRef,
        op: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<()>> {
        Box::pin(async move {
            self.ensure_session_pin(target)
                .await
                .map(|_| ())
                .map_err(|e| pool_failure(e, op, Some(target.clone())))
        })
    }
    fn dispatch<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<Option<ports::DispatchLease>>> {
        Box::pin(async move {
            let refusal = |error| pool_failure(error, operation, Some(target.clone()));
            let Some(id) = self.ensure_session_pin(target).await.map_err(refusal)? else {
                return Ok(None);
            };
            let pool = self.pool();
            let session = String::from(target.session_id.clone());
            if pool.is_endpoint_retired() {
                return Err(refusal(PoolError::EndpointRetired));
            }
            let lease = pool.dispatch_lease(id).await.map_err(refusal)?;
            let door = self
                .account_door(builder, id, &lease)
                .await
                .map_err(refusal)?;
            if door.retirement.is_cancelled() {
                let account = pool.account(id).map_err(refusal)?;
                return Err(refusal(PoolError::RuntimeRetired(
                    account.label.as_str().to_owned(),
                )));
            }
            if let Some(owner) = self
                .for_session(target)
                .and_then(|d| d.owners.existing(target))
                && let Some(catalog) = owner.catalog().await
                && let Some(model) = catalog.effective_settings().model
            {
                pool.set_session_family(session, ModelFamily::for_model(Some(&model)));
            }
            Ok(Some(
                Box::new(Lease { _lease: lease }) as ports::DispatchLease
            ))
        })
    }
    fn load<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<(Option<ports::DispatchLease>, Option<ports::LoadTicket>)>> {
        Box::pin(async move { Ok((self.dispatch(builder, target, operation).await?, None)) })
    }
    fn on_session_closed(&self, _target: &SessionRef) {}
}
pub(crate) struct Lease {
    pub(crate) _lease: DispatchLease,
}
impl ports::DispatchLeaseHandle for Lease {}
impl DoorProfile for ProfileLaunch {
    fn unavailable(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> ConversationOperationFailure {
        pool_failure(PoolError::Unavailable, operation, Some(target.clone()))
    }
    fn take_detail(&self, id: Uuid) -> Option<String> {
        self.pool.take_detail(id)
    }
    fn record_family(&self, session: String, model: Option<&str>) {
        self.pool
            .set_session_family(session, ModelFamily::for_model(model));
    }
    fn restored(&self, session: String, model: Option<&str>) {
        self.pool.record_live(self.id, session.clone());
        self.record_family(session, model);
    }
    fn retire(&self, session: &str) {
        self.pool.retire_session(session);
    }
    fn prompt_fence(
        &self,
        session: &str,
        existing: bool,
        now: chrono::DateTime<chrono::Utc>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<EndpointPromptFence> {
        match self.pool.prompt_fence_action(self.id, session, existing) {
            codex_router_antigravity_pool::PromptFenceAction::UseActive => {
                Ok(EndpointPromptFence::UseActive)
            }
            codex_router_antigravity_pool::PromptFenceAction::RestorePinned => {
                codex_router_state::antigravity_accounts::new_identity(now)
                    .map(EndpointPromptFence::RestorePinned)
                    .map_err(|_| self.unavailable(target, operation))
            }
        }
    }
    fn confirm_restore(
        &self,
        reply: Option<&provider_session_machines::session_owner::SessionOwnerReply>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<()> {
        self.pool
            .prompt_restore_decision(reply)
            .map_err(|e| pool_failure(e, operation, Some(target.clone())))
    }
}
pub(super) fn pool_failure(
    error: PoolError,
    operation: &OperationId,
    target: Option<SessionRef>,
) -> ConversationOperationFailure {
    let kind = match error {
        PoolError::Busy => ConversationOperationFailureKind::Busy,
        PoolError::Authentication(_) | PoolError::Reauthenticating(_) => {
            ConversationOperationFailureKind::AuthenticationRequired
        }
        PoolError::NoEligible(_)
        | PoolError::RuntimeRetired(_)
        | PoolError::EndpointRetired
        | PoolError::Unavailable => ConversationOperationFailureKind::Unavailable,
    };
    failure(
        kind,
        ConversationOperationFailureStage::Validation,
        ProviderOperationEffect::None,
        &error.to_string(),
        operation.clone(),
        target,
    )
}
