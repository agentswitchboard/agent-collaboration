use crate::{
    approval_harness::{ClaudeSdkApprovalAttachment, Drain},
    client::{ClaudeSdkClient, Launch, Writer},
    item_projection::Projection,
    locked,
    protocol::{BridgeError, Method, Notice},
    settings_catalog::{Settings, report},
};
use provider_session_machines::{
    ProviderSettingsCatalog,
    harness_lifecycle::{
        SessionCreatedSetupFact, SessionHarnessPayloads, SessionLifecycleFact, SessionLifecyclePort,
    },
};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use session_event_model::{CapabilityReport, ProviderAuthStatus, SessionEvent, SessionSettings};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    sync::{Arc, Mutex},
};
use switchboard_approval_ports::{
    ApprovalScope, ApprovalTurnId, LocalSessionBindingId, MacWaitCause,
};
use switchboard_harness_contracts::{
    AcceptedRunSettings, ActivationRefusal, ActivationSetup, ApprovalLease, ApprovalLeaseBinding,
    ApprovalLeaseRefusalReason, BeforeOfferApprovalLeaseRefusal, CancelDrainStart, CancelDrainWait,
    CancelReservationRefusal, CatalogueFact, CatalogueRequest, CloseAttempt, CloseFact,
    CloseUncertainty, CreateAttempt, CreatedSetupFact, CreatedSetupReport, CreationEffect,
    DispatchAuthorization, DispatchResult, EventRefusal, ExactTurn, FastObserved, FastRequest,
    HandOverRefusal, HarnessBinding, HarnessContent, HarnessOwnerEvents, HarnessOwnerRecovery,
    HarnessProvider, HarnessSessionId, Held, InputId, LifecycleRefusal, LifecycleReply,
    ObservedSetting, ObservedTurnApprovalLeaseRefusal, OpenAttempt, OpenRequest, OpenSetup,
    OpeningFact, OpeningFailure, OwnerAddress, OwnerEvidence, OwnerHarnessBinding,
    OwnerIncarnation, PermissionModeReport, PromptCompletion, PromptContent, ProviderSettingKind,
    ProviderSettingsUpdate, ProviderWireFailure, ProviderWireFailureKind, ReplayCompleteness,
    ReplyAdmission, RequestedProviderSettings, ReservedWorkReply, RestoreLoadReadback,
    RestoreModeOutcome, RestoreSettingRefusal, RestoreVia, RestoredMode, RestoredOpening,
    RunAttempt, RunRetirement, SessionGeneration, SessionObservation, SettingApplication,
    SettingAttempt, SettingEvidence, SettingFact, SettingObservation, SettingOffer, SettingValueId,
    SetupReport, SteerIdlePolicy, StopReason, StreamTurn, TakeBackRefusal, TransportRun, TurnId,
    TurnMembership, WireOutcome, WorkOfferRefusal, WorkReply,
};
use switchboard_harness_shared_mechanics::{
    cancel_wait::{CancelWaitBegin, CancelWaitTable},
    opening::{
        Command, Effect, OpenCreateRequest, OpeningAdapter, OpeningRow, OpeningTable,
        RestoreDecision, RestoreMilestone, RestoreOpening, SendRestoreDecision, SetterWrite, Slot,
    },
    run_ledger::{HandOverCheck, HandOverCommit, OfferRefusal, RunLedger, RunOpening},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;
mod dispatch;
mod opening;
mod reader;

pub struct ProviderConfig {
    pub launch: Launch,
    pub clock: Arc<dyn RuntimeClock>,
    pub tasks: TaskTracker,
    pub approvals: Arc<dyn Fn() -> Option<ClaudeSdkApprovalAttachment> + Send + Sync>,
    pub retirement: CancellationToken,
    pub setup: Arc<dyn Fn(&OpenSetup) -> Value + Send + Sync>,
    pub authorize_full_access: Arc<dyn Fn(OpenAttempt) -> bool + Send + Sync>,
    pub authorize_elevation: Arc<dyn Fn(&DispatchAuthorization) -> bool + Send + Sync>,
}
type BindingFor<C> = Arc<dyn Fn(&C) -> Option<LocalSessionBindingId> + Send + Sync>;
pub struct ClaudeSdkProvider<C> {
    config: Arc<ProviderConfig>,
    binding: BindingFor<C>,
    state: Arc<Mutex<State>>,
}
impl<C> ClaudeSdkProvider<C> {
    pub fn notify_session_closed(&self, session: &str, run: Option<TransportRun>) {
        let mut state = locked(&self.state);
        let runs: Vec<_> = state
            .ledger
            .runs_named(session)
            .filter(|r| run.is_none_or(|target| target == *r))
            .collect();
        for key in &runs {
            state.ledger.retire_run(*key);
            if let Some(route) = state.routes.remove(key) {
                route.retire();
            }
        }
        drop(state);
        if let Some(attachment) = (self.config.approvals)() {
            for key in runs {
                attachment.end(key, None, MacWaitCause::SessionClosed);
            }
        }
    }
    pub fn new(config: ProviderConfig, binding: BindingFor<C>) -> Self {
        Self {
            config: Arc::new(config),
            binding,
            state: Default::default(),
        }
    }
}
#[derive(Default)]
struct State {
    ledger: RunLedger<Work>,
    routes: BTreeMap<TransportRun, Route>,
    cancel: CancelWaitTable<Drain>,
}
struct Route {
    completions: switchboard_harness_shared_mechanics::CarrierSender<
        DispatchAuthorization,
        crate::protocol::Reply,
    >,
    writer: Writer,
    settings: Settings,
    stop: CancellationToken,
    scope: Option<(ExactTurn, Option<ApprovalScope>, Uuid)>,
    pending: BTreeMap<DispatchAuthorization, Work>,
}
impl Route {
    fn settle_pending(&mut self, unauthorized: bool) {
        while let Some(key) = self.pending.keys().next().cloned() {
            let failure = if unauthorized {
                BridgeError::Unauthorized
            } else {
                BridgeError::OutcomeUnknown
            };
            dispatch::settle(self, key, Err(failure));
        }
    }

    fn retire(mut self) {
        self.stop.cancel();
        self.settle_pending(false);
    }
}
struct Work {
    reply: ReservedWorkReply,
    method: Method,
    params: Value,
    kind: Option<ProviderSettingKind>,
}
struct HeldSession {
    client: ClaudeSdkClient,
    settings: Settings,
    // A query may send its first init before the bridge answers session/open.
    opening_resets: Vec<HarnessSessionId>,
    projection: Projection,
    skills: Option<session_event_model::ProviderOffers>,
}
struct Adapter;
struct Signal;
impl SendRestoreDecision for Signal {
    fn send(self, _: RestoreDecision) {}
}
impl OpeningAdapter for Adapter {
    type OpenedSession = HeldSession;
    type SettingPlan = SettingAttempt;
    type Settings = SessionSettings;
    type Skills = ();
    type Capabilities = CapabilityReport;
    type RestoreSignal = Signal;
    fn accept_catalogue(
        _: &mut HeldSession,
        a: AcceptedRunSettings,
    ) -> SetupReport<CapabilityReport, SessionSettings> {
        report(&ProviderSettingsCatalog::from_record(a.catalogue))
    }
    fn plan_setting_put_back(
        _: String,
        a: SettingAttempt,
        _: Option<String>,
    ) -> Result<SettingAttempt, LifecycleRefusal> {
        if !matches!(
            a.setting.kind,
            ProviderSettingKind::Mode | ProviderSettingKind::Fast
        ) || a.value.0 == "bypassPermissions"
        {
            return Err(LifecycleRefusal::SettingValueNotOffered);
        }
        Ok(a)
    }
}
struct Owner {
    config: Arc<ProviderConfig>,
    address: OwnerAddress,
    state: Arc<Mutex<State>>,
    table: Mutex<OpeningTable<Adapter>>,
    stop: CancellationToken,
    restorations: Mutex<BTreeMap<SessionGeneration, (String, Writer)>>,
}
impl Owner {
    fn run(&self, generation: SessionGeneration) -> TransportRun {
        TransportRun {
            incarnation: self.address.incarnation,
            generation,
        }
    }
    fn step(
        &self,
        attempt: OpenAttempt,
        command: Command<Adapter>,
    ) -> Result<Effect<Adapter>, LifecycleRefusal> {
        let mut table = locked(&self.table);
        let instance = table
            .targeted(attempt)
            .ok_or(LifecycleRefusal::OpeningNotHeld)?
            .instance()
            .clone();
        table
            .apply(Slot::for_attempt(attempt), &instance, command)
            .map_err(|e| e.reason)
    }
    fn retire(&self, generation: SessionGeneration) {
        let run = self.run(generation);
        let mut state = locked(&self.state);
        state.ledger.retire_run(run);
        if let Some(route) = state.routes.remove(&run) {
            route.retire();
        }
        drop(state);
        locked(&self.restorations).remove(&generation);
        let mut table = locked(&self.table);
        let slot = Slot::Run(generation);
        if let Some(id) = table.get(slot).map(|r| r.instance().clone()) {
            let _ = table.apply(slot, &id, Command::Retire);
        }
        drop(table);
        if let Some(attachment) = (self.config.approvals)() {
            attachment.end(run, None, MacWaitCause::SessionClosed);
        }
    }
}
pub struct ClaudeSdkOwnerBinding<C> {
    owner: Arc<Owner>,
    binding: BindingFor<C>,
}
impl<C> Drop for ClaudeSdkOwnerBinding<C> {
    fn drop(&mut self) {
        self.owner.stop.cancel();
        let keys: Vec<_> = locked(&self.owner.state)
            .routes
            .keys()
            .filter(|r| r.incarnation == self.owner.address.incarnation)
            .copied()
            .collect();
        for run in keys {
            self.owner.retire(run.generation)
        }
    }
}
impl<C: 'static> HarnessOwnerRecovery for ClaudeSdkProvider<C> {
    fn give_up_owner(&self, id: OwnerIncarnation, inputs: &BTreeSet<InputId>) -> OwnerEvidence {
        let mut state = locked(&self.state);
        let evidence = state.ledger.give_up_owner(id, inputs);
        let State { ledger, routes, .. } = &mut *state;
        routes.retain(|run, route| {
            if run.incarnation == id {
                ledger.retire_run(*run);
                route.stop.cancel();
                false
            } else {
                true
            }
        });
        evidence
    }
}
impl<C: Send + 'static> HarnessProvider<SessionHarnessPayloads<C>> for ClaudeSdkProvider<C> {
    fn bind(
        &self,
        owner: OwnerAddress,
        _: Arc<dyn HarnessOwnerEvents<ProviderAuthStatus>>,
    ) -> Box<dyn OwnerHarnessBinding<SessionHarnessPayloads<C>>> {
        Box::new(ClaudeSdkOwnerBinding {
            binding: self.binding.clone(),
            owner: Arc::new(Owner {
                address: owner,
                state: self.state.clone(),
                table: Mutex::default(),
                config: self.config.clone(),
                stop: self.config.retirement.child_token(),
                restorations: Mutex::default(),
            }),
        })
    }
    fn model_catalogue(
        &self,
        request: CatalogueRequest,
        reply: LifecycleReply<CatalogueFact>,
    ) -> Result<(), LifecycleRefusal> {
        let state = locked(&self.state);
        let route = match request {
            CatalogueRequest::Session { owner, run } => state.routes.get(&TransportRun {
                incarnation: owner.incarnation,
                generation: run,
            }),
            CatalogueRequest::Harness => state.routes.values().next(),
        };
        let result = route.map_or(
            CatalogueFact::Unavailable(LifecycleRefusal::CatalogueUnavailable),
            |r| CatalogueFact::Reported(r.settings.catalogue().into_record()),
        );
        drop(state);
        reply.send(result);
        Ok(())
    }
}
struct Lease {
    owner: Arc<Owner>,
    turn: ExactTurn,
    token: Uuid,
}
impl ApprovalLease for Lease {}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(route) = locked(&self.owner.state).routes.get_mut(&self.turn.run)
            && route
                .scope
                .as_ref()
                .is_some_and(|(_, _, id)| *id == self.token)
        {
            route.scope = None;
        }
    }
}
impl<C> ClaudeSdkOwnerBinding<C> {
    fn lease(
        &self,
        turn: ExactTurn,
        context: C,
    ) -> Result<Box<dyn ApprovalLease>, ApprovalLeaseRefusalReason> {
        let missing = ApprovalLeaseRefusalReason::ContextUnavailable;
        if turn.run.incarnation != self.owner.address.incarnation {
            return Err(missing);
        }
        let generation = NonZeroU64::new(turn.run.generation.number()).ok_or(missing)?;
        let turn_id = ApprovalTurnId::parse(&turn.turn.0.to_string()).map_err(|_| missing)?;
        let scope = (self.binding)(&context)
            .map(|id| ApprovalScope::from_admitted_turn(id, generation, turn_id));
        let token = Uuid::now_v7();
        let mut state = locked(&self.owner.state);
        let route = state.routes.get_mut(&turn.run).ok_or(missing)?;
        if route.scope.is_some() {
            return Err(ApprovalLeaseRefusalReason::AlreadyActive);
        }
        route.scope = Some((turn, scope, token));
        Ok(Box::new(Lease {
            owner: self.owner.clone(),
            turn,
            token,
        }))
    }
}
impl<C> ApprovalLeaseBinding<C> for ClaudeSdkOwnerBinding<C> {
    fn install_approval_lease_before_offer(
        &self,
        t: ExactTurn,
        c: C,
    ) -> Result<Box<dyn ApprovalLease>, BeforeOfferApprovalLeaseRefusal> {
        self.lease(t, c).map_err(BeforeOfferApprovalLeaseRefusal)
    }
    fn install_approval_lease_for_observed_turn(
        &self,
        t: ExactTurn,
        c: C,
    ) -> Result<Box<dyn ApprovalLease>, ObservedTurnApprovalLeaseRefusal> {
        self.lease(t, c).map_err(ObservedTurnApprovalLeaseRefusal)
    }
}

#[cfg(test)]
#[path = "provider_binding_test.rs"]
mod tests;
