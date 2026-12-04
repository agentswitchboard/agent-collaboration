//! Thread-safe approval custody service serializing all run-gate and wait steps under one lock.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest};
use state_machine_core::StateTag as _;
use switchboard_approval_holder::waiting_request::{
    LinkAttemptDisposition, WaitEffect, gate_access::may_enqueue,
};
use switchboard_approval_ports::{
    ApprovalAsk, ApprovalCustodyPort, ApprovalHarnessPort, CustodyApprovalValues,
    LocalSessionBindingId, MacWaitEnded, ReplyHandleUnavailable, SessionBindingCustodyPort,
    WaitingRequestId,
};
use switchboard_run_gate::{CallKey, LinkAttempt, RunAuthority, RunGateEvent};

use crate::{
    executor::{
        SameLinkRaisePolicy, admit_ask_locked, attempt_settled_locked, claim_deliver_ending_locked,
        reply_handle_unavailable_locked, submit_claimed_locked, wait_ended_locked,
    },
    executor_gate::{
        StepContext, begin_run_authority_locked, publish_all_due_locked, run_gate_event_locked,
    },
    ports::{
        ApprovalCustodyLinkCallbacks, ApprovalIdMint, ApprovalLinkPort, ApprovalSessionRecordPort,
        CustodyObserver, LinkDispatch, NoopCustodyObserver,
    },
    state::{CustodyState, PendingWireCommand},
};

/// Owns the run gate, live session bindings, and active waits for one Router run.
pub struct ApprovalCustodyService<H, L, S, M>
where
    L: ApprovalLinkPort,
    S: ApprovalSessionRecordPort,
{
    state: Mutex<CustodyState<L::Enrollment, L::Connection, S::ManagedAssociation>>,
    values: CustodyApprovalValues,
    harness: H,
    link: L,
    session_record: S,
    id_mint: M,
    observer: Arc<dyn CustodyObserver>,
}

impl<H, L, S, M> ApprovalCustodyService<H, L, S, M>
where
    H: ApprovalHarnessPort,
    L: ApprovalLinkPort,
    S: ApprovalSessionRecordPort,
    M: ApprovalIdMint,
{
    #[must_use]
    pub fn new(
        authority: RunAuthority<L::Enrollment>,
        values: CustodyApprovalValues,
        harness: H,
        link: L,
        session_record: S,
        id_mint: M,
    ) -> Self {
        Self::with_observer(
            authority,
            values,
            harness,
            link,
            session_record,
            id_mint,
            Arc::new(NoopCustodyObserver),
        )
    }

    /// Creates a custody service waiting for its first real Router run authority from the link.
    #[must_use]
    pub fn new_awaiting_authority(
        values: CustodyApprovalValues,
        harness: H,
        link: L,
        session_record: S,
        id_mint: M,
    ) -> Self {
        Self {
            state: Mutex::new(CustodyState::awaiting_authority()),
            values,
            harness,
            link,
            session_record,
            id_mint,
            observer: Arc::new(NoopCustodyObserver),
        }
    }

    #[must_use]
    pub fn with_observer(
        authority: RunAuthority<L::Enrollment>,
        values: CustodyApprovalValues,
        harness: H,
        link: L,
        session_record: S,
        id_mint: M,
        observer: Arc<dyn CustodyObserver>,
    ) -> Self {
        Self {
            state: Mutex::new(CustodyState::new(authority)),
            values,
            harness,
            link,
            session_record,
            id_mint,
            observer,
        }
    }

    /// Installs or switches the active run authority, fencing any waits of a prior run first.
    pub fn begin_run_authority(&self, authority: RunAuthority<L::Enrollment>) {
        let commands = {
            let mut state = self.lock();
            let ctx = self.step_context();
            begin_run_authority_locked(&mut state, authority, &ctx)
        };
        self.dispatch_wire_commands(commands);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn authority(&self) -> Option<RunAuthority<L::Enrollment>> {
        self.lock()
            .run
            .as_ref()
            .map(|active| active.authority.clone())
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.lock()
            .run
            .as_ref()
            .is_some_and(|active| active.gate.ready_link().is_some())
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn outstanding_count(&self) -> usize {
        self.lock().outstanding_count()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn active_wait_count(&self) -> usize {
        let state = self.lock();
        state.waits.len() + state.awaiting_run.len()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn ending_conflicts(&self) -> Vec<crate::RecordedEndingConflict> {
        self.lock().conflicts.iter().cloned().collect()
    }

    /// Processes an incoming `DeliverEnding` call: records the claim BEFORE invoking `on_reply`,
    /// then runs the final permit, start, and inline harness submission.
    pub fn handle_deliver_ending_with_ack(
        &self,
        authority: RunAuthority<L::Enrollment>,
        link: LinkAttempt<L::Connection>,
        request: DeliverEndingRequest,
        on_reply: impl FnOnce(DeliverEndingReply),
    ) -> Option<DeliverEndingReply> {
        let claim = {
            let mut state = self.lock();
            let ctx = self.step_context();
            claim_deliver_ending_locked(&mut state, authority, link, request, &ctx)
        };
        if let Some(reply) = claim.reply {
            on_reply(reply);
        }
        if let Some(waiting_request) = claim.claimed_wait {
            let mut state = self.lock();
            let ctx = self.step_context();
            submit_claimed_locked(&mut state, &waiting_request, &ctx);
        }
        self.dispatch_wire_commands(claim.commands);
        claim.reply
    }

    /// Processes an incoming `DeliverEnding` call and immediately submits any claimed reply.
    #[cfg(any(test, feature = "test-support"))]
    pub fn handle_deliver_ending(
        &self,
        authority: RunAuthority<L::Enrollment>,
        link: LinkAttempt<L::Connection>,
        request: DeliverEndingRequest,
    ) -> Option<DeliverEndingReply> {
        self.handle_deliver_ending_with_ack(authority, link, request, |_| {})
    }

    /// Feeds an asynchronous Raise or Stop attempt settlement from the link into custody.
    pub fn on_attempt_settled(
        &self,
        waiting_request: &WaitingRequestId,
        call: CallKey<L::Connection>,
        disposition: LinkAttemptDisposition,
    ) {
        let commands = {
            let mut state = self.lock();
            let ctx = self.step_context();
            let mut commands = attempt_settled_locked(
                &mut state,
                waiting_request,
                call,
                disposition,
                true,
                SameLinkRaisePolicy::BlockUntilReconnect,
                &ctx,
            );
            // If an in-flight call settled and freed a link slot, retry any other due calls.
            publish_all_due_locked(&mut state, &mut commands);
            commands
        };
        self.dispatch_wire_commands(commands);
    }

    /// Feeds one `RunGateEvent` into custody's gate and carries out any resulting effects.
    pub fn on_run_gate_event(&self, event: RunGateEvent<L::Enrollment, L::Connection>) -> bool {
        let (accepted, commands) = {
            let mut state = self.lock();
            let ctx = self.step_context();
            run_gate_event_locked(&mut state, event, &ctx)
        };
        self.dispatch_wire_commands(commands);
        accepted
    }

    /// Publishes any currently due Raise or Stop calls while the gate is ready.
    pub fn pump_due_calls(&self) {
        let commands = {
            let mut state = self.lock();
            let mut commands = Vec::new();
            publish_all_due_locked(&mut state, &mut commands);
            commands
        };
        self.dispatch_wire_commands(commands);
    }

    fn lock(
        &self,
    ) -> MutexGuard<'_, CustodyState<L::Enrollment, L::Connection, S::ManagedAssociation>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn step_context(&self) -> StepContext<'_, H> {
        StepContext {
            harness: &self.harness,
            values: &self.values,
            observer: self.observer.as_ref(),
        }
    }

    fn dispatch_wire_commands(
        &self,
        mut pending: Vec<PendingWireCommand<L::Enrollment, L::Connection>>,
    ) {
        while !pending.is_empty() {
            let batch = std::mem::take(&mut pending);
            for command in batch {
                match command {
                    PendingWireCommand::Register {
                        authority,
                        call,
                        request,
                    } => {
                        self.link.register_run(authority, call, request);
                    }
                    PendingWireCommand::Raise {
                        waiting_request,
                        authority,
                        call,
                        request,
                    } => {
                        self.observer.before_wire_dispatch();
                        let follow_up = {
                            let mut state = self.lock();
                            let ctx = self.step_context();
                            let effect = WaitEffect::<
                                WaitingRequestId,
                                L::Connection,
                                L::Enrollment,
                            >::Raise {
                                authority: authority.clone(),
                                call: call.clone(),
                                request: (*request).clone(),
                            };
                            let permitted = state.waits.contains_key(&waiting_request)
                                && state.run.as_ref().is_some_and(|active| {
                                    !active.gate.is_terminal() && may_enqueue(&active.gate, &effect)
                                });
                            if !permitted {
                                attempt_settled_locked(
                                    &mut state,
                                    &waiting_request,
                                    call,
                                    LinkAttemptDisposition::NotReached,
                                    false,
                                    SameLinkRaisePolicy::BlockUntilReconnect,
                                    &ctx,
                                )
                            } else {
                                match self.link.send_raise(
                                    waiting_request.clone(),
                                    authority,
                                    call.clone(),
                                    *request,
                                ) {
                                    LinkDispatch::InFlight => Vec::new(),
                                    LinkDispatch::Immediate(disposition) => {
                                        let allow_republish = !matches!(
                                            disposition,
                                            LinkAttemptDisposition::NotReached
                                        );
                                        attempt_settled_locked(
                                            &mut state,
                                            &waiting_request,
                                            call,
                                            disposition,
                                            allow_republish,
                                            SameLinkRaisePolicy::BlockUntilReconnect,
                                            &ctx,
                                        )
                                    }
                                    LinkDispatch::CapacityFull => attempt_settled_locked(
                                        &mut state,
                                        &waiting_request,
                                        call,
                                        LinkAttemptDisposition::NotReached,
                                        false,
                                        SameLinkRaisePolicy::KeepEligible,
                                        &ctx,
                                    ),
                                }
                            }
                        };
                        pending.extend(follow_up);
                    }
                    PendingWireCommand::Stop {
                        waiting_request,
                        authority,
                        call,
                        request,
                    } => {
                        self.observer.before_wire_dispatch();
                        let follow_up = {
                            let mut state = self.lock();
                            let ctx = self.step_context();
                            let effect = WaitEffect::<
                                WaitingRequestId,
                                L::Connection,
                                L::Enrollment,
                            >::Stop {
                                authority: authority.clone(),
                                call: call.clone(),
                                request: (*request).clone(),
                            };
                            let permitted = state.waits.contains_key(&waiting_request)
                                && state.run.as_ref().is_some_and(|active| {
                                    !active.gate.is_terminal() && may_enqueue(&active.gate, &effect)
                                });
                            if !permitted {
                                attempt_settled_locked(
                                    &mut state,
                                    &waiting_request,
                                    call,
                                    LinkAttemptDisposition::NotReached,
                                    false,
                                    SameLinkRaisePolicy::BlockUntilReconnect,
                                    &ctx,
                                )
                            } else {
                                match self.link.send_stop(
                                    waiting_request.clone(),
                                    authority,
                                    call.clone(),
                                    *request,
                                ) {
                                    LinkDispatch::InFlight => Vec::new(),
                                    LinkDispatch::Immediate(disposition) => {
                                        let allow_republish = !matches!(
                                            disposition,
                                            LinkAttemptDisposition::NotReached
                                        );
                                        attempt_settled_locked(
                                            &mut state,
                                            &waiting_request,
                                            call,
                                            disposition,
                                            allow_republish,
                                            SameLinkRaisePolicy::BlockUntilReconnect,
                                            &ctx,
                                        )
                                    }
                                    LinkDispatch::CapacityFull => attempt_settled_locked(
                                        &mut state,
                                        &waiting_request,
                                        call,
                                        LinkAttemptDisposition::NotReached,
                                        false,
                                        SameLinkRaisePolicy::KeepEligible,
                                        &ctx,
                                    ),
                                }
                            }
                        };
                        pending.extend(follow_up);
                    }
                    PendingWireCommand::RetireConnection { link } => {
                        self.link.retire_connection(link);
                    }
                }
            }
        }
    }
}

impl<H, L, S, M> SessionBindingCustodyPort for ApprovalCustodyService<H, L, S, M>
where
    H: ApprovalHarnessPort,
    L: ApprovalLinkPort,
    S: ApprovalSessionRecordPort,
    M: ApprovalIdMint,
{
    type ManagedAssociation = S::ManagedAssociation;

    fn register_session_binding(
        &self,
        binding: LocalSessionBindingId,
        association: Self::ManagedAssociation,
    ) {
        self.lock().bindings.insert(binding, association);
    }

    fn retire_session_binding(&self, binding: LocalSessionBindingId) {
        self.lock().bindings.remove(&binding);
    }
}

impl<H, L, S, M> ApprovalCustodyPort for ApprovalCustodyService<H, L, S, M>
where
    H: ApprovalHarnessPort,
    L: ApprovalLinkPort,
    S: ApprovalSessionRecordPort,
    M: ApprovalIdMint,
{
    fn admit_ask(&self, ask: ApprovalAsk) {
        let commands = {
            let mut state = self.lock();
            let ctx = self.step_context();
            admit_ask_locked(&mut state, ask, &ctx, &self.session_record, &self.id_mint)
        };
        self.dispatch_wire_commands(commands);
    }

    fn wait_ended(&self, event: MacWaitEnded) {
        let commands = {
            let mut state = self.lock();
            let ctx = self.step_context();
            wait_ended_locked(&mut state, event, &ctx)
        };
        self.dispatch_wire_commands(commands);
    }

    fn reply_handle_unavailable(&self, observation: ReplyHandleUnavailable) {
        let commands = {
            let mut state = self.lock();
            let ctx = self.step_context();
            reply_handle_unavailable_locked(&mut state, observation, &ctx)
        };
        self.dispatch_wire_commands(commands);
    }
}

impl<H, L, S, M> ApprovalCustodyLinkCallbacks<L::Enrollment, L::Connection>
    for ApprovalCustodyService<H, L, S, M>
where
    H: ApprovalHarnessPort + Send + Sync,
    L: ApprovalLinkPort,
    S: ApprovalSessionRecordPort,
    M: ApprovalIdMint,
{
    fn begin_run_authority_callback(&self, authority: RunAuthority<L::Enrollment>) {
        self.begin_run_authority(authority);
    }

    fn handle_deliver_ending_boxed(
        &self,
        authority: RunAuthority<L::Enrollment>,
        link: LinkAttempt<L::Connection>,
        request: DeliverEndingRequest,
        on_reply: Box<dyn FnOnce(DeliverEndingReply) + Send>,
    ) -> Option<DeliverEndingReply> {
        self.handle_deliver_ending_with_ack(authority, link, request, on_reply)
    }

    fn on_attempt_settled_callback(
        &self,
        waiting_request: &WaitingRequestId,
        call: CallKey<L::Connection>,
        disposition: LinkAttemptDisposition,
    ) {
        self.on_attempt_settled(waiting_request, call, disposition);
    }

    fn on_run_gate_event_callback(
        &self,
        event: RunGateEvent<L::Enrollment, L::Connection>,
    ) -> bool {
        self.on_run_gate_event(event)
    }

    fn pump_due_calls_callback(&self) {
        self.pump_due_calls();
    }
}
