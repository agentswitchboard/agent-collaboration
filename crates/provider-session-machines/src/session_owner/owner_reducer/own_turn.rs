//! A turn the program runs by itself, without a prompt: Claude answers when a command it
//! moved to the background ends (T-0244).
//!
//! It is an observed fact beside the owner's own turn, which stays idle. So every prompt,
//! steer, setting and close is decided as if the program did nothing, and an end that never
//! comes blocks nothing. It is published as an ordinary turn, so its items are saved and
//! finished, the Lead is told, and the keep-warm clock counts from its end.

use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::SessionGeneration;
use crate::session_owner::{ObservedOwnTurn, SessionOwnerEffect, SessionPublication};
use crate::session_turn_machine::{SessionTurn, TurnId};
use session_event_model::{InputId, StopReason, TurnLostReason, TurnOutcome};

/// The newest own turn of a run. It stays after its end, so that a reader of snapshots who
/// missed its start still learns of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::session_owner) struct OwnTurn {
    generation: SessionGeneration,
    pub observed: ObservedOwnTurn,
}

impl crate::session_owner::SessionOwnerState {
    pub(super) fn running_own_turn(&self) -> Option<TurnId> {
        self.ports
            .own_turn
            .and_then(|own| own.observed.running_turn())
    }
}

impl OwnerTransition {
    /// The program began to work while no turn is published. A prompt that was offered and
    /// not yet taken does not count: it may still come back unsent.
    pub(super) fn own_turn_observed(
        &mut self,
        generation: SessionGeneration,
        turn: TurnId,
    ) -> OwnerResult {
        if !self.is_live(generation)
            || self.next.published_turn() != SessionTurn::Idle
            || self.next.running_own_turn().is_some()
        {
            return Err(OwnerRejection::IgnoredLate);
        }
        // Nobody sent an input. The turn's own ID stands in for it, so that no reader takes
        // it for a prompt of theirs.
        let input = InputId::new(turn.0.to_string()).map_err(|_| OwnerRejection::IgnoredLate)?;
        self.next.ports.own_turn = Some(OwnTurn {
            generation,
            observed: ObservedOwnTurn::Running(turn),
        });
        self.release(SessionOwnerEffect::Publish(
            SessionPublication::TurnStarted {
                generation,
                turn,
                input,
            },
        ));
        Ok(())
    }

    /// Whether `turn` was the open own turn of `generation`; it has ended then.
    pub(super) fn own_turn_ended(
        &mut self,
        generation: SessionGeneration,
        turn: TurnId,
        outcome: TurnOutcome,
    ) -> bool {
        let open = self.next.ports.own_turn
            == Some(OwnTurn {
                generation,
                observed: ObservedOwnTurn::Running(turn),
            });
        if open {
            self.close_own_turn(outcome);
        }
        open
    }

    /// Another turn starts now. What the program still writes belongs to that one.
    pub(super) fn own_turn_gives_way(&mut self) {
        self.close_own_turn(TurnOutcome::Ended {
            stop_reason: StopReason::Unknown(StopReason::PROVIDER_STARTED_NEXT_TURN.to_owned()),
            local_cause: None,
        });
    }

    /// The run is gone, so nobody can see this turn end.
    pub(super) fn own_turn_lost(&mut self) {
        self.close_own_turn(TurnOutcome::Lost {
            reason: TurnLostReason::ProviderRetired,
        });
    }

    fn close_own_turn(&mut self, outcome: TurnOutcome) {
        let Some(OwnTurn {
            generation,
            observed: ObservedOwnTurn::Running(turn),
        }) = self.next.ports.own_turn
        else {
            return;
        };
        self.next.ports.own_turn = Some(OwnTurn {
            generation,
            observed: ObservedOwnTurn::Ended(turn),
        });
        let idle = self.is_live(generation);
        self.release(SessionOwnerEffect::Publish(SessionPublication::TurnEnded {
            generation,
            turn,
            outcome,
            idle,
        }));
    }
}
