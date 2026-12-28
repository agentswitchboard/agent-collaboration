//! The admitted socket owns outbound calls, its run binding and the reply correlation table.
use central_link_protocol::{
    CorrelationId, DataFrame, DuplicateMacCapabilities, FreshCorrelationId, LinkFrame,
    MAX_PENDING_TYPED_CALLS, MacCall, MacCallAddress, MacCallDeliveryKey, MacCallKind,
    MacCallReply, MacCallSkip, MacCapabilities, SocketMacCallState, TypedCallCorrelations,
    TypedCallResult,
};
use collaboration_central_core::ValidatedMachineConnection;
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::CallFailure;
use router_clock::{ClockInstant, RuntimeClock};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use workspace_ids::{MachineId, RouterRunId};

type MacAnswer = TypedCallResult<MacCallReply>;

#[derive(Default)]
struct ConnectionCallState {
    pending: TypedCallCorrelations<ReplyWaiter>,
    bound_run: Option<RouterRunId>,
    delivery: SocketMacCallState,
    rounds: Arc<central_link_call_composition::SocketApprovalRounds>,
}

struct ConnectionCalls {
    state: Mutex<ConnectionCallState>,
    ended: CancellationToken,
    capacity: Arc<Semaphore>,
}

impl ConnectionCalls {
    fn state(&self) -> MutexGuard<'_, ConnectionCallState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn end(&self) {
        // Serialize detachment against replies and write starts on the old socket.
        let mut state = self.state();
        self.ended.cancel();
        drop(state.pending.drain_pending());
    }
}

#[derive(Clone, Copy, Default)]
enum WritePhase {
    #[default]
    Queued,
    Started,
    Prevented,
}

#[derive(Default)]
struct AttemptWrite {
    phase: Mutex<WritePhase>,
    prevented: CancellationToken,
}

impl AttemptWrite {
    fn start(&self, clock: &dyn RuntimeClock, deadline: ClockInstant) -> bool {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*phase, WritePhase::Queued) || clock.monotonic_now() >= deadline {
            return false;
        }
        *phase = WritePhase::Started;
        true
    }

    fn prevent_or_classify(&self) -> CallFailure {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        match *phase {
            WritePhase::Started => CallFailure::AnswerLost,
            WritePhase::Queued => {
                *phase = WritePhase::Prevented;
                drop(phase);
                self.prevented.cancel();
                CallFailure::NeverReached
            }
            WritePhase::Prevented => CallFailure::NeverReached,
        }
    }
}

struct ReplyWaiter {
    address: MacCallAddress,
    deadline: ClockInstant,
    answer: oneshot::Sender<MacAnswer>,
}

pub(crate) enum ApprovalWriteStart {
    Started(ClockInstant),
    Settled,
}

pub(crate) enum PendingApprovalOutcome {
    Settled,
    Replied(MacAnswer),
}

pub(crate) enum EnqueueApprovalError {
    CapacityFull,
    Failed(CallFailure),
}

impl EnqueueApprovalError {
    fn into_call_failure(self) -> CallFailure {
        match self {
            Self::CapacityFull => CallFailure::NeverReached,
            Self::Failed(failure) => failure,
        }
    }
}

pub(crate) struct QueuedMacCall {
    correlation: FreshCorrelationId,
    waiter: ReplyWaiter,
    write_started: Option<oneshot::Sender<ApprovalWriteStart>>,
    request: Box<MacCall>,
    item: Option<MacCallDeliveryKey>,
    write: Arc<AttemptWrite>,
}

impl QueuedMacCall {
    pub(crate) fn deadline(&self) -> ClockInstant {
        self.waiter.deadline
    }

    pub(crate) fn waits_for_write(&self) -> bool {
        self.write_started.is_some()
    }

    pub(crate) fn start_reply_budget(&mut self, clock: &dyn RuntimeClock) -> ClockInstant {
        if let Some(started) = self.write_started.take() {
            self.waiter.deadline = clock
                .monotonic_now()
                .after(collaboration_central_core::TYPED_LINK_CALL_TIMEOUT);
            let _ = started.send(ApprovalWriteStart::Started(self.waiter.deadline));
        }
        self.deadline()
    }

    pub(crate) fn mark_settled(&mut self) {
        if let Some(started) = self.write_started.take() {
            let _ = started.send(ApprovalWriteStart::Settled);
        }
    }

    pub(crate) fn prewrite_cancellation(&self) -> CancellationToken {
        self.write.prevented.clone()
    }

    pub(crate) fn committed_ending(
        &self,
    ) -> Option<(
        &central_link_protocol::approval_rpc::ApprovalHolderTarget,
        &workspace_ids::ApprovalRequestId,
    )> {
        match (&self.item, &*self.request) {
            (Some(MacCallDeliveryKey::Ending(..)), MacCall::DeliverEnding(ending)) => {
                Some((&ending.target, ending.body.request_id()))
            }
            _ => None,
        }
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn is_approval_ending(&self) -> bool {
        matches!(&*self.request, MacCall::DeliverEnding(_))
    }

    pub(crate) fn approval_notice(
        &self,
    ) -> Option<&central_link_protocol::approval_rpc::ApprovalNoticeEnvelope> {
        if let MacCall::ApprovalNotice(notice) = &*self.request {
            Some(notice)
        } else {
            None
        }
    }

    pub(crate) fn schedule_start(
        &self,
    ) -> Option<&central_link_protocol::schedule_rpc::StartScheduleRun> {
        if let MacCall::StartScheduleRun(envelope) = &*self.request {
            Some(&envelope.body)
        } else {
            None
        }
    }

    pub(crate) fn frame_at(&self, now: ClockInstant) -> LinkFrame {
        let mut request = self.request.clone();
        if let MacCall::StartScheduleRun(envelope) = &mut *request {
            let remaining = self.waiter.deadline.saturating_duration_since(now);
            envelope.body.reply_budget_ms =
                Some(u32::try_from(remaining.as_millis()).unwrap_or(u32::MAX));
        }
        LinkFrame::Data(DataFrame::CallMac {
            correlation_id: self.correlation.wire_id().clone(),
            request,
        })
    }
}

#[derive(Clone)]
pub(crate) struct MacCallSender {
    queue: mpsc::Sender<QueuedMacCall>,
    calls: Arc<ConnectionCalls>,
}

pub(crate) struct MacCallReceiver {
    queue: mpsc::Receiver<QueuedMacCall>,
    calls: Arc<ConnectionCalls>,
}

pub(crate) fn channel(ended: CancellationToken) -> (MacCallSender, MacCallReceiver) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_TYPED_CALLS);
    let calls = Arc::new(ConnectionCalls {
        state: Mutex::default(),
        ended,
        capacity: Arc::new(Semaphore::new(MAX_PENDING_TYPED_CALLS)),
    });
    (
        MacCallSender {
            queue: sender,
            calls: calls.clone(),
        },
        MacCallReceiver {
            queue: receiver,
            calls,
        },
    )
}

impl MacCallSender {
    pub(crate) fn same_socket(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.calls, &other.calls)
    }

    pub(crate) fn end(&self) {
        self.calls.end();
    }

    pub(crate) fn permits(
        &self,
        address: &MacCallAddress,
        organization: &OrganizationId,
        machine: &MachineId,
        enrollment: &EnrollmentId,
    ) -> bool {
        !self.calls.ended.is_cancelled()
            && address.permits(
                organization,
                machine,
                enrollment,
                self.calls.state().bound_run.as_ref(),
            )
    }

    pub(crate) fn approval_rounds(
        &self,
        first_key: Option<&MacCallDeliveryKey>,
    ) -> Option<Arc<central_link_call_composition::SocketApprovalRounds>> {
        let state = self.calls.state();
        if first_key.is_some_and(|key| state.delivery.remembers(key)) {
            return None;
        }
        Some(state.rounds.clone())
    }

    pub(crate) fn excluded_from_recovery_pass(&self) -> Vec<MacCallDeliveryKey> {
        self.calls
            .state()
            .delivery
            .excluded_from_renewal()
            .cloned()
            .collect()
    }

    pub(crate) fn claim_approval_item(
        &self,
        item: MacCallDeliveryKey,
        attempt: central_link_call_composition::ApprovalTry,
    ) -> Result<(), MacCallSkip> {
        attempt.claim(&mut self.calls.state().delivery, item)
    }

    pub(crate) fn finish_approval_item(&self, item: &MacCallDeliveryKey) -> bool {
        self.calls.state().delivery.finish(item)
    }

    pub(crate) fn complete_approval_item(&self, item: &MacCallDeliveryKey) -> bool {
        self.calls.state().delivery.finish_done(item)
    }

    pub(crate) fn settle_approval_item(&self, item: &MacCallDeliveryKey) -> bool {
        self.calls.state().delivery.finish_settled(item)
    }

    pub(crate) fn defer_approval_item(&self, item: &MacCallDeliveryKey) -> bool {
        let mut state = self.calls.state();
        let have_typed_call_room =
            self.calls.capacity.available_permits() > 0 && self.queue.capacity() > 0;
        state
            .delivery
            .defer_for_capacity(item, have_typed_call_room)
    }

    pub(crate) fn reclaim_settled_item(&self, item: &MacCallDeliveryKey) -> bool {
        self.calls.state().delivery.reclaim_settled(item)
    }

    pub(crate) fn recovery_kinds(&self) -> (Option<RouterRunId>, bool) {
        let state = self.calls.state();
        let holder = state
            .bound_run
            .as_ref()
            .filter(|_| state.delivery.handles(MacCallKind::DeliverEnding))
            .cloned();
        (holder, state.delivery.handles(MacCallKind::ApprovalNotice))
    }

    pub(crate) fn supports_schedule_start(&self) -> bool {
        !self.calls.ended.is_cancelled()
            && self
                .calls
                .state()
                .delivery
                .handles(MacCallKind::StartScheduleRun)
    }

    pub(crate) fn supports_create_session(&self) -> bool {
        !self.calls.ended.is_cancelled()
            && self
                .calls
                .state()
                .delivery
                .handles(MacCallKind::CreateSession)
    }

    pub(crate) fn enqueue(
        &self,
        correlation: FreshCorrelationId,
        deadline: ClockInstant,
        request: MacCall,
        address: MacCallAddress,
    ) -> Result<PendingMacCall, CallFailure> {
        self.calls
            .state()
            .delivery
            .check_request(&request)
            .map_err(|_| CallFailure::NeverReached)?;
        self.enqueue_on_socket(correlation, deadline, request, address, None)
            .map_err(EnqueueApprovalError::into_call_failure)
    }

    pub(crate) fn enqueue_claimed_approval(
        &self,
        correlation: FreshCorrelationId,
        deadline: ClockInstant,
        request: MacCall,
        address: MacCallAddress,
        item: MacCallDeliveryKey,
    ) -> Result<PendingMacCall, EnqueueApprovalError> {
        self.enqueue_on_socket(correlation, deadline, request, address, Some(item))
    }

    fn enqueue_on_socket(
        &self,
        correlation: FreshCorrelationId,
        deadline: ClockInstant,
        request: MacCall,
        address: MacCallAddress,
        item: Option<MacCallDeliveryKey>,
    ) -> Result<PendingMacCall, EnqueueApprovalError> {
        let (write_started, wait_for_write) = if item.is_some() {
            let (start, wait) = oneshot::channel();
            (Some(start), Some(wait))
        } else {
            (None, None)
        };
        let slot = self
            .calls
            .capacity
            .clone()
            .try_acquire_owned()
            .map_err(|_| EnqueueApprovalError::CapacityFull)?;
        let (answer, receiver) = oneshot::channel();
        let write = Arc::new(AttemptWrite::default());
        let wire_id = correlation.wire_id().clone();
        self.queue
            .try_send(QueuedMacCall {
                write_started,
                correlation,
                waiter: ReplyWaiter {
                    address,
                    deadline,
                    answer,
                },
                request: Box::new(request),
                item,
                write: write.clone(),
            })
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => EnqueueApprovalError::CapacityFull,
                mpsc::error::TrySendError::Closed(_) => {
                    EnqueueApprovalError::Failed(CallFailure::NeverReached)
                }
            })?;
        Ok(PendingMacCall {
            correlation: wire_id,
            calls: self.calls.clone(),
            answer: receiver,
            deadline,
            write,
            wait_for_write,
            _slot: slot,
        })
    }
}

impl MacCallReceiver {
    pub(crate) async fn recv(&mut self) -> Option<QueuedMacCall> {
        self.queue.recv().await
    }

    pub(crate) fn registered_run(&self) -> Option<RouterRunId> {
        self.calls.state().bound_run.clone()
    }

    pub(crate) fn announce_capabilities(
        &self,
        announcement: MacCapabilities,
    ) -> Result<Option<RouterRunId>, DuplicateMacCapabilities> {
        let mut state = self.calls.state();
        state.delivery.announce(announcement)?;
        Ok(state
            .bound_run
            .as_ref()
            .filter(|_| {
                !self.calls.ended.is_cancelled()
                    && state.delivery.handles(MacCallKind::DeliverEnding)
            })
            .cloned())
    }

    pub(crate) fn should_recover_after_registration(&self) -> bool {
        let state = self.calls.state();
        (state.bound_run.is_none() || state.delivery.has_missed_ending())
            && state.delivery.handles(MacCallKind::DeliverEnding)
    }

    /// Bind a successful registration on this physical socket.
    pub(crate) fn bind_run(&self, run: RouterRunId) {
        let mut state = self.calls.state();
        if !self.calls.ended.is_cancelled()
            && state.bound_run.as_ref().is_none_or(|bound| bound == &run)
        {
            state.delivery.reopen_missed_endings();
            state.bound_run = Some(run);
        }
    }

    /// Keep detachment and binding changes out of the first WebSocket write poll.
    pub(crate) fn start_write<WritePoll>(
        &self,
        queued: QueuedMacCall,
        clock: &dyn RuntimeClock,
        connection: &ValidatedMachineConnection,
        poll_write: impl FnOnce() -> WritePoll,
    ) -> Option<WritePoll> {
        let mut state = self.calls.state();
        if self.calls.ended.is_cancelled()
            || !queued.waiter.address.permits(
                connection.organization_id(),
                connection.machine_id(),
                connection.enrollment_id(),
                state.bound_run.as_ref(),
            )
        {
            return None;
        }
        let deadline = queued.deadline();
        let correlation = queued.correlation.wire_id().clone();
        state
            .pending
            .register(queued.correlation, queued.waiter)
            .ok()?;
        if !queued.write.start(clock, deadline) {
            state.pending.retire(&correlation);
            return None;
        }
        Some(poll_write())
    }

    pub(crate) fn reply_inbox(&self) -> MacReplyInbox {
        MacReplyInbox {
            calls: self.calls.clone(),
        }
    }
}

pub(crate) struct MacReplyInbox {
    calls: Arc<ConnectionCalls>,
}

impl MacReplyInbox {
    pub(crate) async fn renewal_turn(&self) -> bool {
        let rounds = self.calls.state().rounds.clone();
        let (wake, ready) = oneshot::channel();
        !rounds.defer_renewal(move || {
            let _ = wake.send(());
        }) || ready.await.is_ok()
    }
    pub(crate) fn renewal_scan(
        &self,
    ) -> central_link_call_composition::approval_renewal::ApprovalRenewal {
        let state = self.calls.state();
        central_link_call_composition::approval_renewal::ApprovalRenewal::for_socket(
            &state.delivery,
            state.bound_run.clone(),
        )
    }

    pub(crate) fn reopen_missed(&self) -> (Option<RouterRunId>, bool) {
        let mut state = self.calls.state();
        state.delivery.reopen_missed();
        let run = state
            .bound_run
            .clone()
            .filter(|_| state.delivery.handles(MacCallKind::DeliverEnding));
        (run, state.delivery.handles(MacCallKind::ApprovalNotice))
    }

    pub(crate) fn answer(
        &self,
        correlation: &CorrelationId,
        result: MacAnswer,
        clock: &dyn RuntimeClock,
    ) {
        let mut state = self.calls.state();
        if let Some(waiter) = state.pending.take_if(correlation, |waiter| {
            clock.monotonic_now() < waiter.deadline && waiter.address.matches_reply(&result)
        }) {
            let _ = waiter.answer.send(result);
        }
    }
}

impl Drop for MacCallReceiver {
    fn drop(&mut self) {
        self.calls.end();
    }
}

pub(crate) struct PendingMacCall {
    correlation: CorrelationId,
    calls: Arc<ConnectionCalls>,
    answer: oneshot::Receiver<MacAnswer>,
    deadline: ClockInstant,
    write: Arc<AttemptWrite>,
    wait_for_write: Option<oneshot::Receiver<ApprovalWriteStart>>,
    _slot: OwnedSemaphorePermit,
}

impl PendingMacCall {
    pub(crate) async fn wait(mut self, clock: &dyn RuntimeClock) -> Result<MacAnswer, CallFailure> {
        if let Some(started) = self.wait_for_write.take() {
            match tokio::select! {
                biased;
                () = self.calls.ended.cancelled() => return Err(self.write.prevent_or_classify()),
                event = started => event.map_err(|_| self.write.prevent_or_classify())?,
            } {
                ApprovalWriteStart::Started(due) => self.deadline = due,
                ApprovalWriteStart::Settled => return Err(CallFailure::NeverReached),
            }
        }
        self.wait_reply(clock).await
    }

    pub(crate) async fn wait_approval(
        mut self,
        clock: &dyn RuntimeClock,
    ) -> Result<PendingApprovalOutcome, CallFailure> {
        if let Some(started) = self.wait_for_write.take() {
            match tokio::select! {
                biased;
                () = self.calls.ended.cancelled() => return Err(self.write.prevent_or_classify()),
                event = started => event.map_err(|_| self.write.prevent_or_classify())?,
            } {
                ApprovalWriteStart::Started(due) => self.deadline = due,
                ApprovalWriteStart::Settled => return Ok(PendingApprovalOutcome::Settled),
            }
        }
        self.wait_reply(clock)
            .await
            .map(PendingApprovalOutcome::Replied)
    }

    async fn wait_reply(mut self, clock: &dyn RuntimeClock) -> Result<MacAnswer, CallFailure> {
        let answer = tokio::select! {
            biased;
            answer = &mut self.answer => answer.ok(),
            () = self.calls.ended.cancelled() => None,
            () = tokio::task::unconstrained(clock.sleep_until(self.deadline)) => None,
        };
        answer.ok_or_else(|| self.write.prevent_or_classify())
    }
}

impl Drop for PendingMacCall {
    fn drop(&mut self) {
        self.write.prevent_or_classify();
        self.answer.close();
        self.calls.state().pending.retire(&self.correlation);
    }
}

#[cfg(test)]
#[path = "machine_call_queue_test.rs"]
mod tests;
