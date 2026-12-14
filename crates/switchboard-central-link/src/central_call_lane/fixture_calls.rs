//! Registered in-memory calls for tests that drive the lane without a socket.
use super::{
    Arc, CentralCall, CentralCallHandle, CentralCallReply, ConnectionAttempt, RuntimeClock,
    TypedCallResult, WireWriteFence, WorkLinkEnrollment,
};

impl CentralCallHandle {
    pub fn open_registered_for_test(
        &self,
        clock: Arc<dyn RuntimeClock>,
        attempt: ConnectionAttempt,
        enrollment: WorkLinkEnrollment,
    ) {
        self.attach_clock(clock);
        self.registered(attempt, Some(enrollment));
    }

    pub fn take_and_answer_next_for_test(
        &self,
        attempt: &ConnectionAttempt,
        clock: Arc<dyn RuntimeClock>,
        answer: impl FnOnce(&CentralCall) -> CentralCallReply,
    ) -> Option<CentralCall> {
        let now = clock.monotonic_now();
        let fence = WireWriteFence::new(clock);
        let mut write = self.begin_write(attempt, now, &fence)?;
        let correlation = write.correlation().clone();
        let request = *write.request.take()?;
        let reply = answer(&request);
        write.flushed();
        self.answer(
            attempt,
            &correlation,
            TypedCallResult::Answered { reply },
            now,
        );
        Some(request)
    }
}
