//! What a running turn holds for its cancellation: the turn's approval
//! context, its cancellation token and the barrier its permission responses
//! drain through. The client's cancel and the session actor both use it.

pub(crate) use crate::approval_context::ActiveApprovalContext;
use crate::{
    AcpRequestPayloads, AcpRequestPolicy, ExternalProviderRuntimeError,
    acp_transport::TransportRun,
    approval_bridge::{AcpApprovalCustodyAttachment, ConnectionApprovalScope, NoAnswerCarriers},
    approval_drain::OwnerApprovalDrain,
    approval_response_barrier::PermissionResponseBarrier,
};
use provider_session_machines::session_owner::DispatchAuthorization;
#[cfg(feature = "test-observation")]
use provider_session_machines::session_owner::PendingTurnResponse;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use switchboard_harness_contracts::{
    ApprovalLease, ApprovalLeaseRefusalReason, ExactTurn, StopRequestsCause, TurnMembership,
};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

struct ApprovalContextGuard<P: AcpRequestPayloads> {
    bindings: OwnerApprovalBindings<P>,
    provider_session_id: String,
    responses: Arc<PermissionResponseBarrier>,
}

impl<P: AcpRequestPayloads> Drop for ApprovalContextGuard<P> {
    fn drop(&mut self) {
        self.bindings.end_matching(
            &self.provider_session_id,
            |context| Arc::ptr_eq(&context.responses, &self.responses),
            StopRequestsCause::TurnEnded,
        );
    }
}

pub struct OwnerApprovalBindings<P: AcpRequestPayloads> {
    pub(crate) active: Arc<Mutex<HashMap<String, ActiveApprovalContext<P>>>>,
    request_policy: Arc<AcpRequestPolicy<P>>,
    retirement: CancellationToken,
    closing: Arc<AtomicBool>,
    tasks: TaskTracker,
    #[cfg(all(debug_assertions, feature = "test-observation"))]
    lease_installed: Arc<tokio::sync::Notify>,
    approval_custody: Arc<Mutex<Option<ConnectionApprovalScope>>>,
}

impl<P: AcpRequestPayloads> Clone for OwnerApprovalBindings<P> {
    fn clone(&self) -> Self {
        Self {
            active: Arc::clone(&self.active),
            request_policy: Arc::clone(&self.request_policy),
            retirement: self.retirement.clone(),
            closing: Arc::clone(&self.closing),
            tasks: self.tasks.clone(),
            #[cfg(all(debug_assertions, feature = "test-observation"))]
            lease_installed: Arc::clone(&self.lease_installed),
            approval_custody: Arc::clone(&self.approval_custody),
        }
    }
}

pub struct OwnerApprovalLease<P: AcpRequestPayloads> {
    _lease: ApprovalContextGuard<P>,
}

impl<P: AcpRequestPayloads> ApprovalLease for OwnerApprovalLease<P> {}

impl<P: AcpRequestPayloads> OwnerApprovalBindings<P> {
    pub fn attach_approval_custody(
        &self,
        attachment: AcpApprovalCustodyAttachment,
        no_answer_carriers: NoAnswerCarriers,
    ) {
        let mut slot = self
            .approval_custody
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = Some(attachment.for_connection(no_answer_carriers));
    }

    pub(crate) fn approval_custody(&self) -> Option<ConnectionApprovalScope> {
        self.approval_custody
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Emits `MacWaitCause::SessionClosed` for every waiting request belonging to one exact
    /// closing `(incarnation, generation)` of `provider_session_id` (leaving any successor run's
    /// live approvals untouched).
    pub fn notify_session_closed_for_run(
        &self,
        provider_session_id: &str,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        generation: provider_session_machines::SessionGeneration,
    ) {
        let closed = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if active.get(provider_session_id).is_some_and(|context| {
                context.incarnation == incarnation && context.generation == generation
            }) {
                active.remove(provider_session_id).map(|context| {
                    self.close_context(context, StopRequestsCause::GenerationRetired)
                })
            } else {
                None
            }
        };
        if let Some(scope) = &closed {
            scope.mark_ended();
        }
        if let Some(custody) = self.approval_custody() {
            custody.emit_session_closed(provider_session_id, Some(incarnation), Some(generation));
        }
        if let Some(scope) = closed {
            scope.finish();
        }
    }

    /// Emits `MacWaitCause::SessionClosed` for every waiting request belonging to
    /// `provider_session_id` across all runs (only when Central itself settled the whole session).
    pub fn notify_session_closed(&self, provider_session_id: &str) {
        let closed = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            active
                .remove(provider_session_id)
                .map(|context| self.close_context(context, StopRequestsCause::GenerationRetired))
        };
        if let Some(scope) = &closed {
            scope.mark_ended();
        }
        if let Some(custody) = self.approval_custody() {
            custody.emit_session_closed(provider_session_id, None, None);
        }
        if let Some(scope) = closed {
            scope.finish();
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn policy_operation_id(&self, context: &P::Context) -> P::OperationId {
        self.request_policy.operation_id(context)
    }

    #[cfg(all(debug_assertions, feature = "test-observation"))]
    pub async fn wait_for_held_turn_for_test(
        &self,
        session: &str,
    ) -> provider_session_machines::session_turn_machine::TurnId {
        loop {
            let installed = self.lease_installed.notified();
            if let Some(turn) = self.held_turn_for_test(session) {
                return turn;
            }
            installed.await;
        }
    }

    #[cfg(all(debug_assertions, feature = "test-observation"))]
    pub fn held_turn_for_test(
        &self,
        provider_session_id: &str,
    ) -> Option<provider_session_machines::session_turn_machine::TurnId> {
        self.active.lock().ok()?.get(provider_session_id)?.turn
    }

    pub(crate) fn new(
        active: Arc<Mutex<HashMap<String, ActiveApprovalContext<P>>>>,
        request_policy: Arc<AcpRequestPolicy<P>>,
        retirement: CancellationToken,
    ) -> Self {
        Self {
            active,
            request_policy,
            retirement,
            closing: Arc::default(),
            tasks: TaskTracker::new(),
            #[cfg(all(debug_assertions, feature = "test-observation"))]
            lease_installed: Arc::default(),
            approval_custody: Arc::new(Mutex::new(None)),
        }
    }

    /// The SDK can stop polling its tasks on EOF. Keep the admitted callback
    /// alive until ACP has stopped its policy and settled the responder.
    pub(crate) fn spawn_callback(
        &self,
        connection: &agent_client_protocol::ConnectionTo<agent_client_protocol::Agent>,
        callback: impl Future<Output = Result<(), agent_client_protocol::Error>> + Send + 'static,
    ) -> Result<(), agent_client_protocol::Error> {
        let tracked = self.tasks.spawn(callback);
        let retirement = self.retirement.clone();
        connection.spawn(async move {
            let result = match tracked.await {
                Ok(result) => result,
                Err(_) => Err(agent_client_protocol::Error::internal_error()),
            };
            result.inspect_err(|_| retirement.cancel())
        })
    }

    pub(crate) fn stop_connection(&self) {
        let closed: Vec<_> = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.closing.store(true, Ordering::Relaxed);
            active
                .drain()
                .map(|(_, context)| self.close_context(context, StopRequestsCause::ConnectionLost))
                .collect()
        };
        // Mark every active scope ended BEFORE acquiring `admission_order` inside
        // `emit_connection_lost` so no paused callback can register a wait after teardown.
        for scope in &closed {
            scope.mark_ended();
        }
        if let Some(custody) = self.approval_custody() {
            custody.emit_connection_lost();
        }
        for scope in closed {
            scope.finish();
        }
    }

    pub(crate) async fn drain_connection(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }

    #[cfg(feature = "test-observation")]
    pub(crate) fn observe_scope_drain(
        &self,
        session: &str,
    ) -> Option<(Vec<PendingTurnResponse>, impl Future<Output = ()> + use<P>)> {
        let responses = Arc::clone(&self.active.lock().ok()?.get(session)?.responses);
        let pending = responses.pending_responses();
        Some((pending, async move { responses.wait_drained().await }))
    }

    #[cfg(feature = "test-observation")]
    pub(crate) fn scope_lock_probe(
        &self,
        session: &str,
    ) -> Option<impl Fn() -> bool + Send + Sync + use<P>> {
        let scopes = self.active.clone();
        let responses = Arc::clone(&scopes.lock().ok()?.get(session)?.responses);
        Some(move || scopes.try_lock().is_ok() && responses.lock_available_for_test())
    }

    fn end_turn(&self, session: &str, turn: ExactTurn) {
        self.end_matching(
            session,
            |context| context.exact_turn() == Some(turn),
            StopRequestsCause::TurnEnded,
        );
    }

    pub(crate) fn apply_membership(
        &self,
        session: &str,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        change: TurnMembership,
    ) {
        match change {
            TurnMembership::End { run, turn } | TurnMembership::RemoveOnRevoke { run, turn } => {
                self.end_turn(
                    session,
                    ExactTurn {
                        run: TransportRun {
                            incarnation,
                            generation: run,
                        },
                        turn,
                    },
                );
            }
            TurnMembership::Retire(generation) => {
                self.retire_run(
                    session,
                    TransportRun {
                        incarnation,
                        generation,
                    },
                );
            }
            TurnMembership::Provisional { .. } | TurnMembership::ObservedEligible { .. } => {}
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn apply_membership_for_test(
        &self,
        session: &str,
        incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        change: TurnMembership,
    ) {
        self.apply_membership(session, incarnation, change);
    }

    pub(crate) fn retire_run(&self, session: &str, run: TransportRun) {
        self.end_matching(
            session,
            |context| {
                context.incarnation == run.incarnation && context.generation == run.generation
            },
            StopRequestsCause::GenerationRetired,
        );
    }

    fn end_matching(
        &self,
        session: &str,
        matches_scope: impl FnOnce(&ActiveApprovalContext<P>) -> bool,
        cause: StopRequestsCause,
    ) {
        let closed = {
            let mut active = self
                .active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !active.get(session).is_some_and(matches_scope) {
                return;
            }
            let Some(context) = active.remove(session) else {
                return;
            };
            let cause = if self.retirement.is_cancelled() {
                StopRequestsCause::ConnectionLost
            } else {
                cause
            };
            (self.close_context(context, cause), cause)
        };
        // Mark scope cancelled/ended BEFORE acquiring `admission_order` inside `emit_*` so any
        // paused callback holding a `PermissionResponseGuard` is deterministically fenced out.
        closed.0.mark_ended();
        if let Some(custody) = self.approval_custody() {
            match closed.1 {
                StopRequestsCause::ConnectionLost => custody.emit_connection_lost(),
                StopRequestsCause::GenerationRetired => {
                    // Run-generation retirement does not prove SessionClosed; report only that
                    // this generation's reply path is retired.
                    custody.emit_reply_handle_unavailable_for_run(
                        session,
                        closed.0.context.incarnation,
                        closed.0.context.generation,
                    );
                }
                StopRequestsCause::TurnCancelled => {
                    if let Some(turn) = closed.0.context.turn {
                        custody.emit_turn_stopped(
                            session,
                            closed.0.context.incarnation,
                            closed.0.context.generation,
                            turn,
                        );
                    }
                }
                StopRequestsCause::TurnEnded => {
                    // Ordinary turn completion does not prove an explicit TurnStopRequested.
                }
            }
        }
        closed.0.finish();
    }

    fn close_context(
        &self,
        context: ActiveApprovalContext<P>,
        cause: StopRequestsCause,
    ) -> ClosingApprovalScope<P> {
        let had_pending = context.responses.close();
        // Reserve the join before releasing the active map. Connection
        // teardown must see a retirement's work even before it can be woken.
        let stop = if had_pending {
            self.drain(&context).and_then(|drain| {
                let reservation = drain.reserve_policy_stop(true)?;
                Some((drain, reservation, cause))
            })
        } else {
            None
        };
        ClosingApprovalScope { context, stop }
    }

    fn drain(&self, context: &ActiveApprovalContext<P>) -> Option<OwnerApprovalDrain<P>> {
        Some(OwnerApprovalDrain {
            turn: context.exact_turn()?,
            cancelling: context.cancelling.clone(),
            approval: Arc::clone(&context.approval),
            request_policy: Arc::clone(&self.request_policy),
            responses: Arc::clone(&context.responses),
            stop: Arc::clone(&context.stop),
            tasks: self.tasks.clone(),
        })
    }

    pub fn install(
        &self,
        provider_session_id: String,
        run: TransportRun,
        turn: provider_session_machines::session_turn_machine::TurnId,
        context: P::Context,
    ) -> Result<OwnerApprovalLease<P>, ExternalProviderRuntimeError> {
        self.install_lease(provider_session_id, run, turn, context)
            .map_err(|reason| {
                ExternalProviderRuntimeError::Operation(
                    match reason {
                        ApprovalLeaseRefusalReason::ContextUnavailable => {
                            "provider approval context unavailable"
                        }
                        ApprovalLeaseRefusalReason::AlreadyActive => {
                            "a provider approval context is already active"
                        }
                    }
                    .to_owned(),
                )
            })
    }

    pub(crate) fn install_lease(
        &self,
        provider_session_id: String,
        run: TransportRun,
        turn: provider_session_machines::session_turn_machine::TurnId,
        mut context: P::Context,
    ) -> Result<OwnerApprovalLease<P>, ApprovalLeaseRefusalReason> {
        {
            let active = self
                .active
                .lock()
                .map_err(|_| ApprovalLeaseRefusalReason::ContextUnavailable)?;
            self.check_install(&active, &provider_session_id)?;
        }
        let operation_id = Arc::new(self.request_policy.operation_id(&context));
        self.request_policy
            .bind_owner_scope(&mut context, ExactTurn { run, turn });
        let approval = Arc::new(context);
        let responses = Arc::new(PermissionResponseBarrier::default());
        let mut active = self
            .active
            .lock()
            .map_err(|_| ApprovalLeaseRefusalReason::ContextUnavailable)?;
        self.check_install(&active, &provider_session_id)?;
        let displaced = active.insert(
            provider_session_id.clone(),
            ActiveApprovalContext {
                approval,
                operation_id,
                generation: run.generation,
                incarnation: run.incarnation,
                turn: Some(turn),
                cancelling: tokio_util::sync::CancellationToken::new(),
                responses: Arc::clone(&responses),
                stop: Arc::default(),
            },
        );
        drop(active);
        #[cfg(all(debug_assertions, feature = "test-observation"))]
        self.lease_installed.notify_waiters();
        drop(displaced);
        Ok(OwnerApprovalLease {
            _lease: ApprovalContextGuard {
                bindings: self.clone(),
                provider_session_id,
                responses,
            },
        })
    }

    fn check_install(
        &self,
        active: &HashMap<String, ActiveApprovalContext<P>>,
        session: &str,
    ) -> Result<(), ApprovalLeaseRefusalReason> {
        if self.closing.load(Ordering::Relaxed) || self.retirement.is_cancelled() {
            return Err(ApprovalLeaseRefusalReason::ContextUnavailable);
        }
        if active.contains_key(session) {
            return Err(ApprovalLeaseRefusalReason::AlreadyActive);
        }
        Ok(())
    }

    pub fn begin_cancel(
        &self,
        provider_session_id: &str,
        authorization: &DispatchAuthorization,
    ) -> Option<OwnerApprovalDrain<P>> {
        let provider_session_machines::session_owner::AuthorizationTarget::ExistingTurn { turn } =
            authorization.target
        else {
            return None;
        };
        let exact = ExactTurn {
            run: TransportRun {
                incarnation: authorization.incarnation,
                generation: authorization.run,
            },
            turn,
        };
        let drain = {
            let contexts = self.active.lock().ok()?;
            let context = contexts.get(provider_session_id)?;
            (context.exact_turn() == Some(exact))
                .then(|| self.drain(context))
                .flatten()?
        };
        drain.mark_cancelling();
        if let Some(custody) = self.approval_custody() {
            custody.emit_turn_stopped(
                provider_session_id,
                exact.run.incarnation,
                exact.run.generation,
                exact.turn,
            );
        }
        Some(drain)
    }
}

struct ClosingApprovalScope<P: AcpRequestPayloads> {
    context: ActiveApprovalContext<P>,
    stop: Option<(OwnerApprovalDrain<P>, TaskTrackerToken, StopRequestsCause)>,
}

impl<P: AcpRequestPayloads> ClosingApprovalScope<P> {
    fn mark_ended(&self) {
        self.context.cancelling.cancel();
        self.context.responses.signal_end();
    }

    fn finish(self) {
        self.mark_ended();
        if let Some((drain, reservation, cause)) = self.stop {
            drain.spawn_policy_stop(reservation, cause);
        }
    }
}
