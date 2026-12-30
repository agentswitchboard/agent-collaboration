//! Bind each owner to its route and recover the run ledger when ownership ends.
#[path = "session/work_binding.rs"]
mod work_binding;

use crate::{
    approvals::reply_slots::CodexScope,
    projection::thread_history::History,
    server_lookup::{CodexServerRequest, ConnectionInputs},
    session::{connection::Connection, work_frame::Work},
};
use provider_session_machines::harness_lifecycle::SessionHarnessPayloads;
use session_event_model::{HarnessRequestPayloads, ProviderAuthStatus};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_harness_approval_custody::{OwnerApprovalBindings, OwnerCancelDrainExecutor};
use switchboard_harness_contracts::{
    AcceptedRunSettings, CatalogueFact, CatalogueRequest, ExactTurn, HarnessOwnerEvents,
    HarnessOwnerRecovery, HarnessProvider, HarnessSessionId, InputId, LifecycleRefusal,
    LifecycleReply, OpenAttempt, OwnerAddress, OwnerEvidence, OwnerHarnessBinding,
    OwnerIncarnation, OwnerInputEvidence, RequestPolicy, TransportRun, TurnId,
};
use switchboard_harness_shared_mechanics::run_ledger::RunLedger;
use tokio::sync::mpsc;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub struct CodexAppServerHarnessProvider<P: HarnessRequestPayloads> {
    pub(crate) inputs: Arc<ConnectionInputs>,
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
pub(crate) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}
#[derive(Default)]
pub(crate) struct Route {
    pub(crate) ledger: RunLedger<Work>,
    pub(crate) session: Option<HarnessSessionId>,
    pub(crate) opening: Option<(OpenAttempt, CancellationToken)>,
    pub(crate) held: Option<HeldThread>,
    pub(crate) active: Option<Active>,
    pub(crate) stopped: CancellationToken,
}
#[derive(Clone, Default)]
pub(crate) struct ObservedLease {
    turn: Arc<Mutex<Option<ObservedTurn>>>,
    pub(crate) changed: Arc<tokio::sync::Notify>,
}

struct ObservedTurn {
    id: TurnId,
    installed: Option<(ExactTurn, router_clock::ClockInstant)>,
}

impl ObservedLease {
    pub(crate) fn begin_turn(&self, id: TurnId) {
        *lock(&self.turn) = Some(ObservedTurn {
            id,
            installed: None,
        });
    }
    pub(crate) fn end_turn(&self) {
        *lock(&self.turn) = None;
    }
    pub(crate) fn current(&self) -> Option<(ExactTurn, router_clock::ClockInstant)> {
        lock(&self.turn).as_ref()?.installed
    }
    pub(crate) fn matches(&self, turn: ExactTurn) -> bool {
        self.current().is_some_and(|(current, _)| current == turn)
    }
    fn expects(&self, turn: TurnId) -> bool {
        lock(&self.turn)
            .as_ref()
            .is_some_and(|current| current.id == turn)
    }
    fn install(&self, turn: ExactTurn, at: router_clock::ClockInstant) -> bool {
        let mut current = lock(&self.turn);
        let Some(active) = current.as_mut().filter(|active| active.id == turn.turn) else {
            return false;
        };
        active.installed = Some((turn, at));
        drop(current);
        self.changed.notify_one();
        true
    }
}
pub(crate) type LiveSkills = Arc<Mutex<crate::session::skills::SkillPaths>>;
pub(crate) struct Active {
    pub(crate) skills: LiveSkills,
    pub(crate) observed_lease: ObservedLease,
    pub(crate) run: TransportRun,
    pub(crate) sender: mpsc::Sender<Work>,
    pub(crate) cancel: CancellationToken,
    pub(crate) settings: AcceptedRunSettings,
}
pub(crate) struct HeldThread {
    pub(crate) skills: LiveSkills,
    pub(crate) settings: crate::session::catalog::ActiveSettings,
    pub(crate) attempt: OpenAttempt,
    pub(crate) session: HarnessSessionId,
    pub(crate) connection: Connection,
    pub(crate) history: History,
    pub(crate) setup: switchboard_harness_contracts::OpenSetup,
}
pub(crate) struct Binding<P: HarnessRequestPayloads> {
    pub(crate) owner: OwnerAddress,
    pub(crate) route: Arc<Mutex<Route>>,
    pub(crate) tasks: TaskTracker,
    pub(crate) inputs: Arc<ConnectionInputs>,
    pub(crate) events: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    pub(crate) approvals: OwnerApprovalBindings<P, CodexScope>,
    pub(crate) drains: OwnerCancelDrainExecutor<P, CodexScope>,
    pub(crate) policy: Arc<dyn RequestPolicy<P>>,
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
                Ok(Ok(record)) => CatalogueFact::Reported(record.record()),
                _ => CatalogueFact::Unavailable(LifecycleRefusal::CatalogueUnavailable),
            });
        });
        Ok(())
    }
}
