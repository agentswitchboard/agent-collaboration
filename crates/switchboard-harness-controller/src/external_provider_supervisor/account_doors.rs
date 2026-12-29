use super::{
    ConnectionShutdown, ConversationOperationFailure, ExternalProviderBinding,
    ExternalProviderSupervisor, OperationId, ProviderOperationCompletion, RuntimeBinding,
    SessionRef, SupervisorInner,
};
use crate::{
    provider_session_setup::{BindingSessionSetup, session_work_roots::ProviderWorkRoots},
    session_authority::ReservationHandle,
    session_owner_door::SessionOwnerSnapshotObserver,
};
use collaboration_protocol::{EndpointRef, ProviderBindingIdentity, ProviderOperationKind};
use futures_util::future::BoxFuture;
use provider_session_machines::session_owner::SessionSnapshot;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
pub type Door = Arc<RuntimeBinding>;
/// What a managed worker tells its account. Every callback is bound to that exact door epoch.
pub struct AccountReports {
    /// A turn of one of its sessions ended, whoever had started it.
    pub turn_ended: Arc<dyn Fn() + Send + Sync>,
    pub begin: Box<dyn Fn() -> Option<u64> + Send + Sync>,
    pub refused: Box<dyn Fn(u64) -> BoxFuture<'static, Option<String>> + Send + Sync>,
}

/// Hears the end of every turn on one worker.
struct TurnEnds(Arc<dyn Fn() + Send + Sync>);

impl SessionOwnerSnapshotObserver for TurnEnds {
    fn observe(&self, _: &str, _: u64, previous: &SessionSnapshot, current: &SessionSnapshot) {
        use provider_session_machines::ProviderSessionActivity::Running;
        // Two turns can follow each other without a pause between them, and a turn that the
        // program began by itself has no record of its end.
        let next_turn = previous.last_live_turn != current.last_live_turn;
        if next_turn || (previous.activity() == Running && current.activity() != Running) {
            (self.0)();
        }
    }
}

impl RuntimeBinding {
    pub(super) fn begin_login_use(&self) -> Option<u64> {
        (self.account_reports.as_ref()?.begin)()
    }

    pub(super) async fn explain_login_refusal(
        &self,
        sign_ins: Option<u64>,
        failure: &mut ConversationOperationFailure,
    ) {
        if failure.kind
            == collaboration_protocol::ConversationOperationFailureKind::AuthenticationRequired
            && let Some(report) = &self.account_reports
            && let Some(count) = sign_ins
            && let Some(message) = (report.refused)(count).await
            && let Ok(text) = message.try_into()
        {
            failure.message = text;
        }
    }
}
pub type EndpointDoorError = ConversationOperationFailure;
pub trait DispatchLeaseHandle: Send + Sync {}
pub type DispatchLease = Box<dyn DispatchLeaseHandle>;
pub type LoadTicket = Box<dyn FnOnce() -> Result<(), String> + Send + Sync>;
pub type DoorResult<T> = Result<T, EndpointDoorError>;
pub enum EndpointPromptFence {
    UseActive,
    RestorePinned(Uuid),
}

pub trait CreateSeatTicket: Send {
    /// Places the session on its worker, closed to prompts until this ticket settles.
    /// A ticket dropped unsettled takes the session off again.
    fn place_created(&self) -> crate::session_authority::PlaceCreatedSession;
    fn settle_created_session(
        self: Box<Self>,
        operation: OperationId,
        registered: bool,
        completion: ProviderOperationCompletion,
    ) -> BoxFuture<'static, ProviderOperationCompletion>;
}

pub enum CreateSeat<'a> {
    Reserved {
        reservation: Arc<dyn ReservationHandle>,
        start: BoxFuture<'a, DoorResult<Door>>,
    },
    /// The account is chosen. Its worker may still have to start, for as long as its
    /// program needs.
    Selected {
        profile: switchboard_session_store_contracts::RecordedAccountProfileId,
        start: BoxFuture<'a, DoorResult<(Door, Box<dyn CreateSeatTicket>)>>,
    },
}

pub trait EndpointDoorPoolPort: Send + Sync {
    fn is_active(&self) -> bool;
    fn retired_message(&self) -> String;
    fn live_doors(&self) -> Vec<Door>;
    fn for_session(&self, target: &SessionRef) -> Option<Door>;
    fn pin(&self, target: &SessionRef) -> Option<Uuid>;
    fn install_attachment(&self, record: Box<dyn FnOnce(&mut EndpointAttachments) + '_>);
    fn attachments(&self) -> EndpointAttachments;
    fn finish_agent_work(&self) -> BoxFuture<'_, ConnectionShutdown>;
    fn finish_saves<'a>(&'a self, stop_now: &'a CancellationToken) -> BoxFuture<'a, ()>;
    fn select<'a>(
        &'a self,
        builder: DoorBuilder,
        model: Option<&'a str>,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<CreateSeat<'a>>>;
    fn fork_worker<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
        account: Option<Uuid>,
    ) -> BoxFuture<'a, DoorResult<(Door, Option<DispatchLease>)>>;
    fn passive<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Option<(Door, Option<DispatchLease>)>>;
    fn ensure_session_pin<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> BoxFuture<'a, Result<Option<Uuid>, String>>;
    fn hydrate<'a>(
        &'a self,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<()>>;
    fn dispatch<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<Option<DispatchLease>>>;
    fn load<'a>(
        &'a self,
        builder: DoorBuilder,
        target: &'a SessionRef,
        operation: &'a OperationId,
    ) -> BoxFuture<'a, DoorResult<(Option<DispatchLease>, Option<LoadTicket>)>>;
    fn on_session_closed(&self, target: &SessionRef);
}

pub trait DoorProfile: Send + Sync {
    fn unavailable(&self, target: &SessionRef, operation: &OperationId) -> EndpointDoorError;
    fn take_detail(&self, id: Uuid) -> Option<String>;
    fn record_family(&self, session: String, model: Option<&str>);
    fn restored(&self, session: String, model: Option<&str>);
    fn retire(&self, session: &str);
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    fn prompt_fence(
        &self,
        session: &str,
        existing: bool,
        now: chrono::DateTime<chrono::Utc>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<EndpointPromptFence>;
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    fn confirm_restore(
        &self,
        reply: Option<&provider_session_machines::session_owner::SessionOwnerReply>,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<()>;
}
pub type PoolBoot =
    Box<dyn FnOnce(Door) -> Result<Arc<dyn EndpointDoorPoolPort>, &'static str> + Send>;

pub struct DoorBuilder {
    pub identity: ProviderBindingIdentity,
    pub(crate) store: Arc<dyn super::SessionStore>,
    pub(crate) clock: Arc<dyn router_clock::RuntimeClock>,
    hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    tokens: Option<crate::session_mcp_token_port::TokenCustody>,
    permit: Arc<crate::binding_dispatch_permit::BindingUncertainty>,
    sequence: Arc<AtomicU64>,
    modes: Arc<BindingSessionSetup>,
    recover_forks: Arc<AttachDoorHook>,
}
impl DoorBuilder {
    pub fn build(&self, binding: ExternalProviderBinding) -> Door {
        let door = compose_door(
            binding,
            &self.clock,
            &self.store,
            &self.hub,
            &self.tokens,
            self.sequence.clone(),
            self.modes.clone(),
        );
        door.owners.install_binding_permit(self.permit.clone());
        (self.recover_forks)(&door);
        door
    }
}
pub(crate) type AttachDoorHook = dyn Fn(&RuntimeBinding) + Send + Sync;

#[derive(Clone, Default)]
pub struct EndpointAttachments {
    pub(crate) work_roots: ProviderWorkRoots,
    pub(crate) snapshot_observers: Vec<Arc<dyn SessionOwnerSnapshotObserver>>,
    #[cfg(any(test, feature = "test-support"))]
    pub approval_hook: Option<Arc<AttachDoorHook>>,
    #[cfg(not(any(test, feature = "test-support")))]
    pub(crate) approval_hook: Option<Arc<AttachDoorHook>>,
}

// Publication and hook installation share one lock. A door receives only
// observers appended since it was last visited.
pub fn apply_attachments_to_door(hooks: &EndpointAttachments, door: &RuntimeBinding) {
    if let Some(attach) = &hooks.approval_hook {
        door.approval_installed.get_or_init(|| attach(door));
    }
    let installed = door.observers_installed.load(Ordering::Relaxed);
    for observer in hooks.snapshot_observers.iter().skip(installed) {
        door.owners.install_snapshot_observer(observer.clone());
    }
    door.observers_installed
        .store(hooks.snapshot_observers.len(), Ordering::Relaxed);
}

enum EndpointTopology {
    Single {
        door: Door,
        hooks: Mutex<EndpointAttachments>,
    },
    Managed(Arc<dyn EndpointDoorPoolPort>),
}
test_visible! {
    pub(crate) struct EndpointEntry {
        pub identity: ProviderBindingIdentity,
        pub requested_modes: Arc<BindingSessionSetup>,
        owner_sequence: Arc<AtomicU64>,
        topology: EndpointTopology,
        recover_forks: Arc<AttachDoorHook>,
    }
}
impl EndpointEntry {
    pub(super) fn new(
        door: Door,
        owner_sequence: Arc<AtomicU64>,
        boot: Option<PoolBoot>,
        recover_forks: Arc<AttachDoorHook>,
    ) -> Result<Self, &'static str> {
        let topology = match boot {
            Some(install) => EndpointTopology::Managed(install(door.clone())?),
            None => EndpointTopology::Single {
                door: door.clone(),
                hooks: Mutex::default(),
            },
        };
        Ok(Self {
            identity: door.identity.clone(),
            requested_modes: door.session_setup.clone(),
            owner_sequence,
            topology,
            recover_forks,
        })
    }
    /// An endpoint of managed accounts. It has no program of its own: each account's
    /// worker starts when a session needs it.
    pub(super) fn managed(
        identity: ProviderBindingIdentity,
        pool: Arc<dyn EndpointDoorPoolPort>,
        recover_forks: Arc<AttachDoorHook>,
    ) -> Self {
        Self {
            identity,
            requested_modes: Arc::default(),
            owner_sequence: Arc::default(),
            topology: EndpointTopology::Managed(pool),
            recover_forks,
        }
    }
    pub(super) fn install_boot(
        &self,
        door: Door,
        boot: Option<PoolBoot>,
    ) -> Result<(), &'static str> {
        let managed = self
            .pool()
            .ok_or("external provider endpoint binding must be unique")?;
        let install = boot.ok_or("external provider endpoint binding must be unique")?;
        if self.identity != door.identity || !Arc::ptr_eq(managed, &install(door)?) {
            return Err("account does not belong to this provider endpoint");
        }
        Ok(())
    }
    pub(super) fn owner_sequence(&self) -> Arc<AtomicU64> {
        self.owner_sequence.clone()
    }
    pub(super) fn pool(&self) -> Option<&Arc<dyn EndpointDoorPoolPort>> {
        match &self.topology {
            EndpointTopology::Managed(pool) => Some(pool),
            EndpointTopology::Single { .. } => None,
        }
    }
    pub(crate) fn single(&self) -> Option<&Door> {
        match &self.topology {
            EndpointTopology::Managed(_) => None,
            EndpointTopology::Single { door, .. } => Some(door),
        }
    }
    pub(crate) fn is_active(&self) -> bool {
        match &self.topology {
            EndpointTopology::Managed(pool) => pool.is_active(),
            EndpointTopology::Single { door, .. } => !door.retirement.is_cancelled(),
        }
    }
    pub(crate) fn live_doors(&self) -> Vec<Door> {
        match &self.topology {
            EndpointTopology::Managed(pool) => pool.live_doors(),
            EndpointTopology::Single { door, .. } => {
                self.is_active().then(|| door.clone()).into_iter().collect()
            }
        }
    }
    pub fn install_attachment(&self, record: impl FnOnce(&mut EndpointAttachments)) {
        match &self.topology {
            EndpointTopology::Single { door, hooks } => {
                let mut hooks = hooks.lock().unwrap_or_else(PoisonError::into_inner);
                record(&mut hooks);
                if !door.retirement.is_cancelled() {
                    apply_attachments_to_door(&hooks, door);
                }
            }
            EndpointTopology::Managed(pool) => pool.install_attachment(Box::new(record)),
        }
    }
    fn attachments(&self) -> EndpointAttachments {
        match &self.topology {
            EndpointTopology::Single { hooks, .. } => {
                hooks.lock().unwrap_or_else(PoisonError::into_inner).clone()
            }
            EndpointTopology::Managed(pool) => pool.attachments(),
        }
    }
    pub(crate) fn work_roots(&self) -> ProviderWorkRoots {
        self.attachments().work_roots
    }
    pub(super) async fn finish_agent_work(&self) -> ConnectionShutdown {
        match &self.topology {
            EndpointTopology::Managed(pool) => pool.finish_agent_work().await,
            EndpointTopology::Single { door, .. } => {
                door.owners.finish_agent_work().await;
                door.connection.shutdown().await
            }
        }
    }
    pub(super) async fn finish_saves(&self, stop_now: &CancellationToken) {
        match &self.topology {
            EndpointTopology::Managed(pool) => pool.finish_saves(stop_now).await,
            EndpointTopology::Single { door, .. } => door.owners.finish_saves(stop_now).await,
        }
    }
}
impl SupervisorInner {
    pub fn for_session(&self, target: &SessionRef) -> Option<Door> {
        let entry = self.endpoints.get(&target.endpoint)?;
        entry
            .single()
            .cloned()
            .or_else(|| entry.pool()?.for_session(target))
    }
    pub(crate) fn live_doors(&self) -> Vec<Door> {
        self.endpoints
            .values()
            .flat_map(EndpointEntry::live_doors)
            .collect()
    }
    pub(crate) async fn ensure_session_pin(
        &self,
        target: &SessionRef,
    ) -> Result<Option<Uuid>, String> {
        match self.pool_for(&target.endpoint) {
            Some(pool) => pool.ensure_session_pin(target).await,
            None => Ok(None),
        }
    }
    pub(crate) fn pin(&self, target: &SessionRef) -> Option<Uuid> {
        self.pool_for(&target.endpoint)?.pin(target)
    }
    fn pool_for(&self, id: &EndpointRef) -> Option<&Arc<dyn EndpointDoorPoolPort>> {
        self.endpoints.get(id)?.pool()
    }
    pub(crate) fn on_session_closed(&self, target: &SessionRef) {
        if let Some(pool) = self.pool_for(&target.endpoint) {
            pool.on_session_closed(target);
        }
    }
    pub(super) fn door_builder(&self, entry: &EndpointEntry) -> DoorBuilder {
        DoorBuilder {
            identity: entry.identity.clone(),
            store: self.store.clone(),
            clock: self.clock.clone(),
            hub: self.owner_hub.clone(),
            tokens: self.mcp_tokens.clone(),
            permit: self.uncertainty.slot(&entry.identity.endpoint),
            sequence: entry.owner_sequence(),
            modes: entry.requested_modes.clone(),
            recover_forks: entry.recover_forks.clone(),
        }
    }
}
impl ExternalProviderSupervisor {
    pub fn session_door(
        &self,
        target: &SessionRef,
    ) -> Option<Arc<crate::session_owner_door::SessionOwnerDoor>> {
        Some(self.inner.for_session(target)?.owners.clone())
    }
    pub(super) async fn passive_warm_door(
        &self,
        target: &SessionRef,
    ) -> Option<(Door, Option<DispatchLease>)> {
        let entry = self.inner.endpoints.get(&target.endpoint)?;
        match entry.pool() {
            Some(pool) => pool.passive(target).await,
            None => entry
                .single()
                .filter(|_| entry.is_active())
                .map(|door| (door.clone(), None)),
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    pub(super) async fn hydrate_dispatch_pin(
        &self,
        target: &SessionRef,
        op: &OperationId,
    ) -> DoorResult<()> {
        if let Some(pool) = self.inner.pool_for(&target.endpoint) {
            // A closed session has no place on a worker. Its own reason comes first.
            self.require_registered_target(
                self.admission_deadline(),
                op,
                target,
                ProviderOperationKind::ConversationCancel,
            )
            .await?;
            pool.hydrate(target, op).await?;
        }
        Ok(())
    }
    test_visible! {
        #[expect(
            clippy::result_large_err,
            reason = "Preserve the typed operation failure at the controller boundary"
        )]
        pub(crate) async fn fence_dispatch(
            &self,
            target: &SessionRef,
            op: &OperationId,
        ) -> DoorResult<Option<DispatchLease>> {
            let Some(entry) = self.inner.endpoints.get(&target.endpoint) else {
                return Ok(None);
            };
            match entry.pool() {
                Some(pool) => {
                    pool.dispatch(self.inner.door_builder(entry), target, op)
                        .await
                }
                None => Ok(None),
            }
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    async fn require_open_for_load(&self, target: &SessionRef, op: &OperationId) -> DoorResult<()> {
        self.require_registered_target(
            self.admission_deadline(),
            op,
            target,
            ProviderOperationKind::ConversationLoad,
        )
        .await
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    pub async fn fence_load(
        &self,
        target: &SessionRef,
        op: &OperationId,
    ) -> DoorResult<(Option<DispatchLease>, Option<LoadTicket>)> {
        let Some(entry) = self.inner.endpoints.get(&target.endpoint) else {
            return Ok((None, None));
        };
        match entry.pool() {
            Some(pool) => {
                // The pool starts a worker and counts the session on its account. A delivery,
                // a schedule or a compact comes here without the check of a load operation.
                self.require_open_for_load(target, op).await?;
                let placed = pool
                    .load(self.inner.door_builder(entry), target, op)
                    .await?;
                // A worker can take long to start. After a close in that time, dropping the
                // ticket gives the place and the load back.
                self.require_open_for_load(target, op).await?;
                Ok(placed)
            }
            None => Ok((None, None)),
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "Preserve the typed operation failure at the controller boundary"
    )]
    pub(super) async fn fence_prompt(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> DoorResult<Option<DispatchLease>> {
        let lease = self.fence_dispatch(target, operation).await?;
        if let Some(door) = self.inner.for_session(target)
            && let Some(profile) = &door.profile
            && let EndpointPromptFence::RestorePinned(attempt) = profile.prompt_fence(
                &String::from(target.session_id.clone()),
                door.owners.existing(target).is_some(),
                self.inner.clock.utc_now(),
                target,
                operation,
            )?
        {
            let owner = self
                .session_owner_for(target)
                .map_err(|_| profile.unavailable(target, operation))?;
            let outcome = owner.restore_for_delivery(attempt).await;
            profile.confirm_restore(
                outcome.as_ref().ok().map(|settled| &settled.reply),
                target,
                operation,
            )?;
        }
        Ok(lease)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn provider_cache_warm_model_for_test(
        &self,
        target: &SessionRef,
    ) -> Option<provider_session_machines::session_setting_machine::SettingValueId> {
        let session = String::from(target.session_id.clone());
        let observers = self
            .inner
            .endpoints
            .get(&target.endpoint)?
            .attachments()
            .snapshot_observers;
        observers
            .iter()
            .find_map(|observer| observer.warm_models_for_test())?
            .confirmed_model(&session)
    }
}
pub(super) fn compose_door(
    binding: ExternalProviderBinding,
    clock: &Arc<dyn router_clock::RuntimeClock>,
    store: &Arc<dyn super::SessionStore>,
    owner_hub: &Arc<switchboard_session_events::ProviderSessionEventHub>,
    mcp_tokens: &Option<crate::session_mcp_token_port::TokenCustody>,
    owner_sequence: Arc<AtomicU64>,
    requested_modes: Arc<BindingSessionSetup>,
) -> Arc<RuntimeBinding> {
    #[cfg(any(test, feature = "test-support"))]
    let owner_door_slot = binding.test_support.owner_door_slot.clone();
    let door_tokens = mcp_tokens.clone();
    let build_door = || {
        let owners = crate::session_owner_door::SessionOwnerDoor::new(
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.hold_writer_capacity,
            |tasks| binding.connection.session_provider(tasks),
            clock.clone(),
            store.clone(),
            owner_hub.clone(),
            binding.retirement.clone(),
            #[cfg(any(test, feature = "test-support"))]
            binding.test_support.preparation_fixture,
        )
        .with_owner_sequence(owner_sequence)
        .with_mcp_tokens(door_tokens);
        #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
        let owners = match binding.work_observer {
            Some(observer) => owners.with_work_observer(observer),
            None => owners,
        };
        let owners = Arc::new(owners);
        if let Some(reports) = &binding.account_reports {
            owners.install_snapshot_observer(Arc::new(TurnEnds(reports.turn_ended.clone())));
        }
        binding.ingress.attach(&owners);
        owners
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let owners = build_door();
    #[cfg(any(test, feature = "test-support"))]
    let owners = {
        let owners = owner_door_slot.get().cloned().unwrap_or_else(build_door);
        let _existing = owner_door_slot.set(owners.clone());
        owners
    };

    Arc::new(RuntimeBinding {
        account_reports: binding.account_reports,
        identity: binding.identity,
        profile: binding.profile,
        install_approval: binding.install_approval,
        connection: binding.connection,
        retirement: binding.retirement,
        session_setup: requested_modes,
        approval_installed: Default::default(),
        observers_installed: Default::default(),
        #[cfg(any(test, feature = "test-support"))]
        owner_door_slot,
        owners,
    })
}
