//! Which placed prompt the agent's output answers (R62): "seen at the agent" is recorded only
//! after the agent's own output on the prompt's turn, never at placement.
//!
//! The agent carries no request id, so a placed prompt is matched by its turn and place. A
//! prompt that started its turn is seen at the turn's first agent output; a prompt steered
//! into a running turn only at agent output placed after its own user message, since output
//! before it answered something earlier. Placement and output come from two streams in
//! either order: whichever arrives second settles the match.
//!
//! Places are the hub's typed view's, and a view numbers afresh after a reset or a Router
//! restart. So whenever the view is attached anew, the prompts the log still reads as placed
//! are awaited again, the output remembered under the old numbering is let go, and every steer
//! is anchored again: after its user message's place in the new view, or, when the new view
//! does not hold that message, from the first place after everything the new view holds. No
//! place of an earlier numbering is ever compared with a place of a later one.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use switchboard_session_log::{PromptVerb, SessionLogKey};
use switchboard_session_payloads::{ItemId, TurnId};

/// How many turns' latest agent output a session remembers for prompts placed after it.
const REMEMBERED_OUTPUT_TURNS: usize = 64;
/// How many placed prompts a session awaits output for; the oldest is let go first.
const MAX_AWAITED_PROMPTS: usize = 256;

/// Which of the turn's agent output answers a placed prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AnsweringOutput {
    /// The prompt started the turn: any agent output on it.
    AnyOnTurn,
    /// The prompt was steered into a running turn: agent output placed after its own user
    /// message, at this place.
    AfterPlace(u64),
    /// A steer whose user message the view, attached anew, does not hold: agent output placed
    /// from this place on, the first after everything that view held.
    FromPlace(u64),
}

impl AnsweringOutput {
    const fn answered_by(self, latest_output_place: u64) -> bool {
        match self {
            Self::AnyOnTurn => true,
            Self::AfterPlace(place) => latest_output_place > place,
            Self::FromPlace(place) => latest_output_place >= place,
        }
    }
}

/// Whether a prompt admitted with `verb` went into `placed_turn` as a steer: it named that
/// running turn. A prompt the agent answered by starting a new turn started it (R65).
pub(crate) fn steered_into(verb: &PromptVerb, placed_turn: &TurnId) -> bool {
    matches!(verb, PromptVerb::Steer { turn_id, .. } if turn_id == placed_turn)
}

/// A prompt the log reads as placed and not yet seen at the agent, to be awaited again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RecordedPlacement {
    pub(crate) request_id: String,
    pub(crate) turn: TurnId,
    pub(crate) user_item: ItemId,
    pub(crate) steered: bool,
}

struct AwaitedPrompt {
    request_id: String,
    turn: TurnId,
    /// The user message the prompt became, by which a steer is anchored again.
    user_item: ItemId,
    answering: AnsweringOutput,
}

#[derive(Default)]
struct SessionOutputs {
    awaited: VecDeque<AwaitedPrompt>,
    /// The latest place of agent output on each recent turn, oldest turn first.
    output_turns: VecDeque<(TurnId, u64)>,
}

impl SessionOutputs {
    fn latest_output_on(&self, turn: &TurnId) -> Option<u64> {
        self.output_turns
            .iter()
            .find(|(output_turn, _)| output_turn == turn)
            .map(|(_, place)| *place)
    }

    fn record_output(&mut self, turn: &TurnId, place: u64) {
        if let Some((_, latest)) = self
            .output_turns
            .iter_mut()
            .find(|(output_turn, _)| output_turn == turn)
        {
            *latest = (*latest).max(place);
            return;
        }
        if self.output_turns.len() == REMEMBERED_OUTPUT_TURNS {
            self.output_turns.pop_front();
        }
        self.output_turns.push_back((turn.clone(), place));
    }

    fn is_awaited(&self, request_id: &str) -> bool {
        self.awaited
            .iter()
            .any(|awaited| awaited.request_id == request_id)
    }

    fn await_prompt(&mut self, awaited: AwaitedPrompt) {
        if self.awaited.len() == MAX_AWAITED_PROMPTS {
            self.awaited.pop_front();
        }
        self.awaited.push_back(awaited);
    }
}

/// A steer's answering output in a view attached anew holding `view` (each item's id and
/// place): after its user message's place there, else from the first place after them all.
fn anchored_steer(view: &[(ItemId, u64)], user_item: &ItemId) -> AnsweringOutput {
    match view.iter().find(|(id, _)| id == user_item) {
        Some((_, place)) => AnsweringOutput::AfterPlace(*place),
        None => AnsweringOutput::FromPlace(
            view.iter()
                .map(|(_, place)| place.saturating_add(1))
                .max()
                .unwrap_or(0),
        ),
    }
}

/// Every session's placed prompts still awaiting the agent's output, and its recent output.
#[derive(Default)]
pub(crate) struct AgentOutputCorrelation {
    sessions: Mutex<BTreeMap<SessionLogKey, SessionOutputs>>,
}

impl AgentOutputCorrelation {
    fn sessions(&self) -> std::sync::MutexGuard<'_, BTreeMap<SessionLogKey, SessionOutputs>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `request_id` was placed on `turn` as the user message `user_item`. `true` when output
    /// answering it was already seen, so it is seen at the agent now; otherwise it awaits that
    /// output. A prompt already awaited again from the log is awaited once, as placed now.
    pub(crate) fn placed(
        &self,
        session: &SessionLogKey,
        request_id: &str,
        turn: &TurnId,
        user_item: &ItemId,
        answering: AnsweringOutput,
    ) -> bool {
        let mut sessions = self.sessions();
        let outputs = sessions.entry(session.clone()).or_default();
        outputs
            .awaited
            .retain(|awaited| awaited.request_id != request_id);
        if outputs
            .latest_output_on(turn)
            .is_some_and(|latest| answering.answered_by(latest))
        {
            return true;
        }
        outputs.await_prompt(AwaitedPrompt {
            request_id: request_id.to_owned(),
            turn: turn.clone(),
            user_item: user_item.clone(),
            answering,
        });
        false
    }

    /// The agent's output was placed at `place` on `turn`. Returns the requests it is the
    /// first answering output of, in the order they were placed; none is returned twice.
    pub(crate) fn agent_output(
        &self,
        session: &SessionLogKey,
        turn: &TurnId,
        place: u64,
    ) -> Vec<String> {
        let mut sessions = self.sessions();
        let outputs = sessions.entry(session.clone()).or_default();
        outputs.record_output(turn, place);
        let mut answered = Vec::new();
        outputs.awaited.retain(|awaited| {
            let answers = awaited.turn == *turn && awaited.answering.answered_by(place);
            if answers {
                answered.push(awaited.request_id.clone());
            }
            !answers
        });
        answered
    }

    /// The hub's view of `session` was attached anew, holding `view` (each item's id and
    /// place), in this run for the first time or after a reset. The output remembered under
    /// the old numbering is let go; the `recorded` prompts not already awaited are awaited
    /// again; and every steer is anchored to the new numbering. Output the view already holds
    /// is told after this, in its new numbering.
    pub(crate) fn view_attached(
        &self,
        session: &SessionLogKey,
        recorded: Vec<RecordedPlacement>,
        view: &[(ItemId, u64)],
    ) {
        let mut sessions = self.sessions();
        let outputs = sessions.entry(session.clone()).or_default();
        outputs.output_turns.clear();
        for awaited in &mut outputs.awaited {
            if awaited.answering != AnsweringOutput::AnyOnTurn {
                awaited.answering = anchored_steer(view, &awaited.user_item);
            }
        }
        for placement in recorded {
            if outputs.is_awaited(&placement.request_id) {
                continue;
            }
            let answering = if placement.steered {
                anchored_steer(view, &placement.user_item)
            } else {
                AnsweringOutput::AnyOnTurn
            };
            outputs.await_prompt(AwaitedPrompt {
                request_id: placement.request_id,
                turn: placement.turn,
                user_item: placement.user_item,
                answering,
            });
        }
    }
}

#[cfg(test)]
#[path = "agent_output_correlation_test.rs"]
mod tests;
