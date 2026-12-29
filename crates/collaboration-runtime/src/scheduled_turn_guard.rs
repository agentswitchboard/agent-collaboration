use super::{
    Failure, HelperTurnFact, HelperTurnNotifier, HelperTurnOutcome, RuntimeClock, StopReason,
    TurnLostReason,
};
pub(super) struct ScheduledTurnGuard<'a> {
    notifier: &'a HelperTurnNotifier,
    clock: &'a dyn RuntimeClock,
    session_id: String,
    turn_id: String,
    ended: bool,
}

impl<'a> ScheduledTurnGuard<'a> {
    pub(super) fn start(
        notifier: &'a HelperTurnNotifier,
        clock: &'a dyn RuntimeClock,
        session_id: &str,
        turn_id: &str,
    ) -> Self {
        notifier.observe_fact(HelperTurnFact::TurnStarted {
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            input_id: None,
            started_at_ms: clock.utc_now().timestamp_millis(),
        });
        Self {
            notifier,
            clock,
            session_id: session_id.to_owned(),
            turn_id: turn_id.to_owned(),
            ended: false,
        }
    }

    pub(super) fn finish(&mut self, outcome: HelperTurnOutcome) {
        if self.ended {
            return;
        }
        self.ended = true;
        self.notifier.observe_fact(HelperTurnFact::TurnEnded {
            session_id: self.session_id.clone(),
            turn_id: self.turn_id.clone(),
            outcome,
            at_ms: self.clock.utc_now().timestamp_millis(),
        });
    }
}

pub(super) fn helper_turn_outcome(observed: Result<(), Failure>) -> HelperTurnOutcome {
    match observed {
        Ok(()) => HelperTurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
        Err(Failure::TurnStopped) => HelperTurnOutcome::Ended {
            stop_reason: StopReason::Cancelled,
            local_cause: None,
        },
        Err(Failure::SessionEnded) => HelperTurnOutcome::Lost {
            reason: TurnLostReason::ProviderRetired,
        },
        Err(Failure::ProtocolViolation) => HelperTurnOutcome::Lost {
            reason: TurnLostReason::ProviderTurnFailed,
        },
    }
}

impl Drop for ScheduledTurnGuard<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.finish(HelperTurnOutcome::Lost {
                reason: TurnLostReason::ProviderRetired,
            });
        }
    }
}
