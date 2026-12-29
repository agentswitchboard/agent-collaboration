//! Registered in-memory calls for tests that drive the lane without a socket.
use central_link_protocol::{CentralCallReply, TypedCallResult};

use super::{
    Arc, CentralCall, CentralCallHandle, ConnectionAttempt, RuntimeClock, WireWriteFence,
    WorkLinkEnrollment,
};

impl CentralCallHandle {
    /// Register a fresh client attempt without exposing client internals to lane users.
    pub fn open_fresh_link_for_test(
        &self,
        clock: Arc<dyn RuntimeClock>,
        enrollment: WorkLinkEnrollment,
    ) -> Option<ConnectionAttempt> {
        use central_link_client::{ClientAction, LinkClient};

        let mut client = LinkClient::new(enrollment.machine_id.clone(), clock.clone());
        let Some(ClientAction::Connect { attempt }) = client.poll_time() else {
            return None;
        };
        self.open_registered_for_test(clock, attempt.clone(), enrollment);
        Some(attempt)
    }

    /// Drive the same activity edge as an admitted Central-to-Mac call.
    pub fn incoming_work_for_test(&self) {
        self.incoming_work();
    }

    pub fn retire_for_test(&self, attempt: &ConnectionAttempt) {
        self.retire(attempt, super::CallEnding::SettingsChanged);
    }

    pub fn end_enrollment_for_test(&self) {
        self.enrollment_ended();
    }

    pub fn new_binding_for_test(&self) {
        self.new_binding();
    }

    pub fn open_registered_for_test(
        &self,
        clock: Arc<dyn RuntimeClock>,
        attempt: ConnectionAttempt,
        enrollment: WorkLinkEnrollment,
    ) {
        self.attach_clock(clock);
        self.registered(attempt, Some(enrollment));
    }

    /// Flush one call without answering it, then run the lane's deadline check.
    pub fn leave_unanswered_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
        advance: impl FnOnce(),
    ) -> Option<CentralCall> {
        let fence = WireWriteFence::new(clock.clone());
        let mut write = self.begin_write(attempt, clock.monotonic_now(), &fence)?;
        let request = *write.request.take()?;
        write.flushed();
        advance();
        self.0.lock().expire(clock.monotonic_now(), &self.0);
        Some(request)
    }

    pub fn refuse_unknown_call_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
    ) -> Option<CentralCall> {
        self.settle_next_for_test(attempt, clock, |_| TypedCallResult::Refused {
            reason: central_link_protocol::LinkCallRefusal::UnknownCall,
        })
    }

    pub fn refuse_central_fault_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
    ) -> Option<CentralCall> {
        self.settle_next_for_test(attempt, clock, |_| TypedCallResult::Refused {
            reason: central_link_protocol::LinkCallRefusal::CentralFault,
        })
    }

    /// Waits until a call of `attempt` can be taken.
    pub async fn call_waiting_for_test(&self, attempt: &ConnectionAttempt) {
        self.ready_to_write(attempt).await;
    }

    pub fn take_and_answer_next_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
        answer: impl FnOnce(&CentralCall) -> CentralCallReply,
    ) -> Option<CentralCall> {
        self.settle_next_for_test(attempt, clock, |request| TypedCallResult::Answered {
            reply: answer(request),
        })
    }

    pub fn settle_next_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
        answer: impl FnOnce(&CentralCall) -> TypedCallResult<CentralCallReply>,
    ) -> Option<CentralCall> {
        let now = clock.monotonic_now();
        let fence = WireWriteFence::new(clock);
        let mut write = self.begin_write(attempt, now, &fence)?;
        let correlation = write.correlation().clone();
        let request = *write.request.take()?;
        let reply = answer(&request);
        write.flushed();
        self.answer(attempt, &correlation, reply, now);
        Some(request)
    }
}
