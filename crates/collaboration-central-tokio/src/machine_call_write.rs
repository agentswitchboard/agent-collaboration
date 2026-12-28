//! Serialize write start against cancellation so a lost answer is never retried as unsent.
use super::{CallFailure, CancellationToken, ClockInstant, Mutex, PoisonError, RuntimeClock};

#[derive(Clone, Copy, Default)]
enum WritePhase {
    #[default]
    Queued,
    Started,
    Prevented,
}

#[derive(Default)]
pub(super) struct AttemptWrite {
    phase: Mutex<WritePhase>,
    pub(super) prevented: CancellationToken,
}

impl AttemptWrite {
    pub(super) fn start(&self, clock: &dyn RuntimeClock, deadline: ClockInstant) -> bool {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*phase, WritePhase::Queued) || clock.monotonic_now() >= deadline {
            return false;
        }
        *phase = WritePhase::Started;
        true
    }

    pub(super) fn prevent_or_classify(&self) -> CallFailure {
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
