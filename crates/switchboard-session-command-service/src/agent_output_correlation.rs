//! Which placed prompt the agent's output answers (R62): "seen at the agent" is recorded only
//! after the agent's own output on the prompt's turn, never at placement.
//!
//! The agent carries no request id, so a placed prompt is matched by its turn and place. A
//! prompt that started its turn is seen at the turn's first agent output; a prompt steered
//! into a running turn only at agent output placed after its own user message, since output
//! before it answered something earlier. Placement and output come from two streams in
//! either order: whichever arrives second settles the match. Held in memory: a prompt placed
//! before a restart keeps reading "placed" until it is asked about again.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::TurnId;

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
}

impl AnsweringOutput {
    const fn answered_by(self, latest_output_place: u64) -> bool {
        match self {
            Self::AnyOnTurn => true,
            Self::AfterPlace(place) => latest_output_place > place,
        }
    }
}

struct AwaitedPrompt {
    request_id: String,
    turn: TurnId,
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

    /// `request_id` was placed on `turn`. `true` when output answering it was already seen,
    /// so it is seen at the agent now; otherwise it awaits that output.
    pub(crate) fn placed(
        &self,
        session: &SessionLogKey,
        request_id: &str,
        turn: &TurnId,
        answering: AnsweringOutput,
    ) -> bool {
        let mut sessions = self.sessions();
        let outputs = sessions.entry(session.clone()).or_default();
        if outputs
            .latest_output_on(turn)
            .is_some_and(|latest| answering.answered_by(latest))
        {
            return true;
        }
        if outputs.awaited.len() == MAX_AWAITED_PROMPTS {
            outputs.awaited.pop_front();
        }
        outputs.awaited.push_back(AwaitedPrompt {
            request_id: request_id.to_owned(),
            turn: turn.clone(),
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
}

#[cfg(test)]
#[path = "agent_output_correlation_test.rs"]
mod tests;
