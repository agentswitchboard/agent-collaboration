//! Protocol adapter for one app-server connection per owner. No process or account selection.
mod permission_translation;
mod question_translation;
mod reply_slots;
mod server_requests;
use reply_slots::NativeAnswerTable;
pub use reply_slots::{CodexApprovalHarness, CodexScope};
mod connection;
mod item_projection;
mod lifecycle;
mod live_session;
mod server_lookup;
pub mod session_machines;
mod streaming_text;
mod thread_history;
mod turn_work;
mod work_binding;
mod work_frame;
use connection::{Connection, Failure};
use provider_session_machines::harness_lifecycle::{
    SessionCreatedSetupFact, SessionHarnessPayloads, SessionLifecyclePort,
};
use serde_json::{Value, json};
#[cfg(unix)]
pub use server_lookup::UnixConnector;
pub use server_lookup::{
    AppServerLiveness, ByteStream, CodexServer, CodexServerLookup, CodexServerRequest,
    CodexServerUnavailable, ConnectFuture, ConnectionInputs, CreationClaim, EmptyClaim,
    LookupFuture, SocketConnector, StdioBridge,
};
use session_event_model::{
    CapabilityReport, HarnessRequestPayloads, ProviderAuthStatus, SessionSettings,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_harness_approval_custody::{OwnerApprovalBindings, OwnerCancelDrainExecutor};
use switchboard_harness_contracts::{
    AcceptedRunSettings, CatalogueFact, CatalogueRequest, ExactTurn, HarnessOwnerEvents,
    HarnessOwnerRecovery, HarnessProvider, HarnessSessionId, InputId, LifecycleRefusal,
    LifecycleReply, OpenAttempt, OwnerAddress, OwnerEvidence, OwnerHarnessBinding,
    OwnerIncarnation, OwnerInputEvidence, RequestPolicy, TransportRun,
};
use switchboard_harness_shared_mechanics::run_ledger::RunLedger;
use thread_history::History;
use tokio::sync::mpsc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use work_frame::Work;

pub struct CodexAppServerHarnessProvider<P: HarnessRequestPayloads> {
    inputs: Arc<ConnectionInputs>,
    policy: Arc<dyn RequestPolicy<P>>,
    scopes: Arc<dyn Fn(OwnerAddress) -> Option<CodexScope> + Send + Sync>,
    tasks: TaskTracker,
    owners: Mutex<BTreeMap<OwnerIncarnation, Arc<Mutex<Route>>>>,
}
impl<P: HarnessRequestPayloads> CodexAppServerHarnessProvider<P> {
    pub fn new(
        inputs: ConnectionInputs,
        policy: Arc<dyn RequestPolicy<P>>,
        scopes: Arc<dyn Fn(OwnerAddress) -> Option<CodexScope> + Send + Sync>,
        tasks: TaskTracker,
    ) -> Self {
        Self {
            inputs: Arc::new(inputs),
            policy,
            scopes,
            tasks,
            owners: Mutex::default(),
        }
    }
}
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
#[derive(Default)]
struct Route {
    ledger: RunLedger<Work>,
    session: Option<HarnessSessionId>,
    opening: Option<(OpenAttempt, CancellationToken)>,
    held: Option<HeldThread>,
    active: Option<Active>,
    stopped: CancellationToken,
}
#[derive(Clone, Default)]
struct ObservedLease {
    installed: Arc<Mutex<Option<(ExactTurn, router_clock::ClockInstant)>>>,
    changed: Arc<tokio::sync::Notify>,
}
impl ObservedLease {
    fn current(&self) -> Option<(ExactTurn, router_clock::ClockInstant)> {
        *lock(&self.installed)
    }
    fn matches(&self, turn: ExactTurn) -> bool {
        self.current().is_some_and(|(current, _)| current == turn)
    }
    fn install(&self, turn: ExactTurn, at: router_clock::ClockInstant) {
        *lock(&self.installed) = Some((turn, at));
        self.changed.notify_one();
    }
    fn clear(&self) {
        *lock(&self.installed) = None;
    }
}
struct Active {
    observed_lease: ObservedLease,
    run: TransportRun,
    sender: mpsc::Sender<Work>,
    cancel: CancellationToken,
    settings: AcceptedRunSettings,
}
struct HeldThread {
    attempt: OpenAttempt,
    session: HarnessSessionId,
    connection: Connection,
    history: History,
    setup: switchboard_harness_contracts::OpenSetup,
}
struct Binding<P: HarnessRequestPayloads> {
    owner: OwnerAddress,
    route: Arc<Mutex<Route>>,
    tasks: TaskTracker,
    inputs: Arc<ConnectionInputs>,
    events: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    approvals: OwnerApprovalBindings<P, CodexScope>,
    drains: OwnerCancelDrainExecutor<P, CodexScope>,
    policy: Arc<dyn RequestPolicy<P>>,
}
impl<P: HarnessRequestPayloads> Drop for Binding<P> {
    fn drop(&mut self) {
        {
            let mut route = lock(&self.route);
            route.stopped.cancel();
            route.held.take();
            route.active.take();
        }
        self.approvals.stop_connection();
    }
}
impl<P: HarnessRequestPayloads> HarnessOwnerRecovery for CodexAppServerHarnessProvider<P> {
    fn give_up_owner(&self, owner: OwnerIncarnation, inputs: &BTreeSet<InputId>) -> OwnerEvidence {
        let Some(route) = lock(&self.owners).remove(&owner) else {
            return inputs
                .iter()
                .cloned()
                .map(|id| (id, OwnerInputEvidence::NoEvidence { slots: vec![] }))
                .collect();
        };
        let mut state = lock(&route);
        state.stopped.cancel();
        state.held.take();
        state.ledger.give_up_owner(owner, inputs)
    }
}
impl<P: HarnessRequestPayloads> HarnessProvider<SessionHarnessPayloads<P::Context>>
    for CodexAppServerHarnessProvider<P>
{
    fn bind(
        &self,
        owner: OwnerAddress,
        events: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    ) -> Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<P::Context>>> {
        let route = Arc::new(Mutex::new(Route::default()));
        let mut owners = lock(&self.owners);
        if let std::collections::btree_map::Entry::Vacant(slot) = owners.entry(owner.incarnation) {
            slot.insert(route.clone());
        } else {
            lock(&route).stopped.cancel()
        }
        drop(owners);
        let approvals = OwnerApprovalBindings::new(
            Arc::default(),
            self.policy.clone(),
            lock(&route).stopped.clone(),
        );
        if let Some(scope) = (self.scopes)(owner) {
            approvals.attach_scope(scope);
        }
        Box::new(Binding {
            owner,
            events,
            route,
            tasks: self.tasks.clone(),
            inputs: self.inputs.clone(),
            drains: OwnerCancelDrainExecutor::new(approvals.clone()),
            approvals,
            policy: self.policy.clone(),
        })
    }
    fn model_catalogue(
        &self,
        request: CatalogueRequest,
        reply: LifecycleReply<CatalogueFact>,
    ) -> Result<(), LifecycleRefusal> {
        let address = match request {
            CatalogueRequest::Harness => self.inputs.new_request(),
            CatalogueRequest::Session { owner, run } => {
                let owners = lock(&self.owners);
                let route = lock(
                    owners
                        .get(&owner.incarnation)
                        .ok_or(LifecycleRefusal::RouteUnavailable)?,
                );
                if route
                    .active
                    .as_ref()
                    .is_none_or(|active| active.run.generation != run)
                {
                    return Err(LifecycleRefusal::RouteUnavailable);
                }
                CodexServerRequest::Existing(
                    route
                        .session
                        .clone()
                        .ok_or(LifecycleRefusal::BoundSessionNotLoaded)?,
                )
            }
        };
        let inputs = self.inputs.clone();
        let clock = inputs.clock.clone();
        self.tasks.spawn(async move {
            let result =
                router_clock::timeout(clock.as_ref(), std::time::Duration::from_secs(30), async {
                    Connection::open(inputs, address).await?.catalogue().await
                })
                .await;
            reply.send(match result {
                Ok(Ok(record)) => CatalogueFact::Reported(Arc::new(record)),
                _ => CatalogueFact::Unavailable(LifecycleRefusal::CatalogueUnavailable),
            });
        });
        Ok(())
    }
}
