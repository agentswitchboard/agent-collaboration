//! A prompt from the line whose turn cannot be recorded goes back to its place (D41: a queued
//! prompt waits until recording has caught up). Its mark says that it may have been sent, so it
//! waits again only when that mark is known to be undone.

use super::{OwnerRejection, OwnerResult, OwnerTransition};
use crate::session_cell_machine::SessionCellEvent;
use crate::session_owner::{
    AuthorizationStatus, AuthorizedWork, DispatchAuthorization, EffectOutcome, InputWait,
    OwnerEffect, OwnerInput, RecordingWait, TurnMembership, UndoProgress,
};
use crate::session_turn_machine::SessionTurn;

impl OwnerTransition {
    /// The prompt of this authorization, when it came from the line and the agent was not asked.
    /// A prompt to an idle session was never in the line: it is refused with the reason (D41).
    pub(super) fn recording_blocked_in_line(
        &self,
        key: &DispatchAuthorization,
    ) -> Option<OwnerInput> {
        let pending = self.next.ports.authorizations.get(key)?;
        let AuthorizedWork::Prompt(input) = &pending.work else {
            return None;
        };
        let sequence = self.prompt_sequence(input, InputWait::Enqueue).ok()?;
        (pending.status == AuthorizationStatus::Offered
            && self.next.prompts.get(&sequence)?.queued
            && self.is_live(input.generation)
            && self.next.turn() == (SessionTurn::Running { turn: input.turn }))
        .then(|| input.clone())
    }

    pub(super) fn put_back_in_line(
        &mut self,
        key: &DispatchAuthorization,
        input: &OwnerInput,
        wait: RecordingWait,
    ) -> OwnerResult {
        let sequence = self.prompt_sequence(input, InputWait::Enqueue)?;
        self.next.ports.authorizations.remove(key);
        self.effects.push(OwnerEffect::CallbackMembership(
            TurnMembership::RemoveOnRevoke {
                run: input.generation,
                turn: input.turn,
            },
        ));
        if let Some(pending) = self.next.prompts.get_mut(&sequence) {
            pending.recording = Some(wait);
        }
        let undo = self.cell_move(SessionCellEvent::Withheld {
            sequence,
            turn: input.turn,
        })?;
        self.apply_entry_effects(undo)
    }

    /// The store answered an undo. One that failed, or whose outcome is unknown, leaves a prompt
    /// that goes back to its place where it is, and the undo is sent again when its time is over.
    /// Never are two on their way: the answer to the second would be taken for a later one.
    pub(super) fn undo_answered(
        &mut self,
        input: &OwnerInput,
        outcome: EffectOutcome,
    ) -> OwnerResult {
        let Some(sequence) = self.returning(input) else {
            return self.dispatch_unmarked(input, outcome);
        };
        if outcome != EffectOutcome::Applied {
            return match self.undo_progress(sequence)? {
                UndoProgress::Overdue => self.undo_again(sequence),
                progress @ (UndoProgress::Asked | UndoProgress::Refused) => {
                    *progress = UndoProgress::Refused;
                    Ok(())
                }
            };
        }
        self.cell_move(SessionCellEvent::UnmarkCommitted { sequence })?;
        let pending = self
            .next
            .prompts
            .get_mut(&sequence)
            .ok_or(OwnerRejection::IgnoredLate)?;
        pending.wait = InputWait::Admission;
        pending.parked_mark = None;
        self.drive_prompt_line()
    }

    /// Its time is over. The store always answers, so an undo without an answer is waited for.
    pub(super) fn undo_expired(&mut self, input: &OwnerInput) -> OwnerResult {
        let Some(sequence) = self.returning(input) else {
            return self.dispatch_unmarked(input, EffectOutcome::Unknown);
        };
        match self.undo_progress(sequence)? {
            UndoProgress::Refused => self.undo_again(sequence),
            progress @ (UndoProgress::Asked | UndoProgress::Overdue) => {
                *progress = UndoProgress::Overdue;
                Ok(())
            }
        }
    }

    fn undo_progress(&mut self, sequence: u64) -> OwnerResult<&mut UndoProgress> {
        self.next
            .prompts
            .get_mut(&sequence)
            .map(|pending| &mut pending.undo)
            .ok_or(OwnerRejection::IgnoredLate)
    }

    fn undo_again(&mut self, sequence: u64) -> OwnerResult {
        let again = self.cell_move(SessionCellEvent::UnmarkFailed { sequence })?;
        self.apply_entry_effects(again)
    }

    fn returning(&self, input: &OwnerInput) -> Option<u64> {
        self.prompt_sequence(input, InputWait::UndoStore)
            .ok()
            .filter(|sequence| self.next.cell.is_returning(*sequence))
    }
}
