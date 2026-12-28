//! The line of one session's prompts that wait for its load, and the one place that decides who
//! has such a prompt: a cancel, a close, or the session's owner.

use collaboration_protocol::{OperationId, SessionRef};
use provider_session_machines::prompt_before_load_machine::{
    PromptBeforeLoad as State, PromptBeforeLoadEvent as Event, PromptBeforeLoadMachine as Machine,
    PromptBeforeLoadRefusal as Refusal, PromptNotHandedOver,
};
use session_event_model::InputId;
use state_machine_core::{StateMachine, TransitionError};
use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    sync::{Arc, Mutex as StdMutex, MutexGuard, PoisonError},
};
use tokio::sync::{Notify, watch};

/// A prompt from the moment it joins the line until its session's owner has it.
pub(crate) struct WaitingPrompt {
    operation: OperationId,
    pub(crate) input_id: InputId,
    state: watch::Sender<State>,
}

impl WaitingPrompt {
    fn apply(&self, event: Event) -> Result<(), TransitionError<Refusal>> {
        let mut answer = Ok(());
        self.state
            .send_if_modified(|state| match Machine::transition(state, event) {
                Ok((next, _)) => {
                    *state = next;
                    true
                }
                Err(refusal) => {
                    answer = Err(refusal);
                    false
                }
            });
        answer
    }

    fn is_before_owner(&self) -> bool {
        matches!(*self.state.borrow(), State::Waiting | State::HandingOver)
    }

    /// `true` when the prompt is cancelled and will not be sent. `false` when it is the owner's
    /// or has ended. While it is handed over this waits: only the answer says which.
    pub(crate) async fn cancel(&self) -> bool {
        let mut state = self.state.subscribe();
        loop {
            match self.apply(Event::Cancel) {
                Ok(()) => return true,
                Err(TransitionError::Domain(Refusal::BeingHandedOver)) => {
                    let _this_prompt_holds_the_sender =
                        state.wait_for(|state| *state != State::HandingOver).await;
                }
                Err(_) => return false,
            }
        }
    }

    /// Resolves when a cancel or a close has ended the prompt.
    async fn ended_from_outside(&self) -> PromptNotHandedOver {
        let mut state = self.state.subscribe();
        let ended = state
            .wait_for(|state| {
                matches!(
                    state,
                    State::Ended(
                        PromptNotHandedOver::Cancelled | PromptNotHandedOver::SessionClosed
                    )
                )
            })
            .await
            .map(|state| *state);
        match ended {
            Ok(State::Ended(reason)) => reason,
            _ => std::future::pending().await,
        }
    }

    /// The last step before the owner is asked to take the prompt. `None` when a cancel or a
    /// close has it already.
    pub(crate) fn hand_over(&self) -> Option<Handover<'_>> {
        self.apply(Event::HandOver).ok().map(|()| Handover(self))
    }
}

/// The owner has been asked to take the prompt. Without its yes the prompt has ended.
pub(crate) struct Handover<'a>(&'a WaitingPrompt);

impl Handover<'_> {
    pub(crate) fn owner_took(self) {
        let _handed_over = self.0.apply(Event::OwnerTook);
    }
}

impl Drop for Handover<'_> {
    fn drop(&mut self) {
        let _only_without_the_owners_yes = self.0.apply(Event::Refused);
    }
}

/// Per session, the prompts that wait for its load, first come first served.
#[derive(Clone, Default)]
pub(crate) struct PromptsBeforeLoad {
    lines: Arc<StdMutex<HashMap<SessionRef, Line>>>,
}

#[derive(Default)]
struct Line {
    next_ticket: u64,
    places: BTreeMap<u64, Arc<WaitingPrompt>>,
    /// A place was left, or a prompt was admitted or ended by a close.
    moved: Arc<Notify>,
}

/// Held until the prompt is the owner's, and by its load until the whole load has ended, also
/// when the prompt itself ended before that.
pub(crate) struct PlaceInLine {
    line: PromptsBeforeLoad,
    target: SessionRef,
    ticket: u64,
    moved: Arc<Notify>,
    prompt: Arc<WaitingPrompt>,
}

impl PromptsBeforeLoad {
    fn lines(&self) -> MutexGuard<'_, HashMap<SessionRef, Line>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn someone_waits(&self, target: &SessionRef) -> bool {
        self.lines().contains_key(target)
    }

    /// Before the prompt's admission reads that the session is open. So a close that is saved
    /// after that read finds the prompt here.
    pub(crate) fn join(
        &self,
        target: &SessionRef,
        operation: OperationId,
        input_id: InputId,
    ) -> PlaceInLine {
        let prompt = Arc::new(WaitingPrompt {
            operation,
            input_id,
            state: watch::Sender::new(State::Joined),
        });
        let mut lines = self.lines();
        let line = lines.entry(target.clone()).or_default();
        let ticket = line.next_ticket;
        line.next_ticket = ticket.wrapping_add(1);
        line.places.insert(ticket, Arc::clone(&prompt));
        PlaceInLine {
            line: self.clone(),
            target: target.clone(),
            ticket,
            moved: Arc::clone(&line.moved),
            prompt,
        }
    }

    /// The prompt of this operation, unless its session's owner has it or it has ended. Two calls
    /// with the same ID can be in the line for a moment, and only one of them is admitted; so this
    /// waits until none is still being admitted.
    pub(crate) async fn before_owner(
        &self,
        target: &SessionRef,
        operation: &OperationId,
    ) -> Option<Arc<WaitingPrompt>> {
        loop {
            let changed = {
                let lines = self.lines();
                let line = lines.get(target)?;
                // Before any state is read: an admission signals without this lock. And under it, so
                // that it is the signal of the line that is read.
                let changed = Arc::clone(&line.moved).notified_owned();
                let same = || {
                    let places = line.places.values();
                    places.filter(|prompt| &prompt.operation == operation)
                };
                if let Some(prompt) = same().find(|prompt| prompt.is_before_owner()) {
                    return Some(Arc::clone(prompt));
                }
                if !same().any(|prompt| *prompt.state.borrow() == State::Joined) {
                    return None;
                }
                changed
            };
            changed.await;
        }
    }

    /// A saved close ends every prompt that came before it, so none of them is sent when the
    /// session is opened again. What the owner has already, the owner ends.
    pub(crate) fn end_for_close(&self, target: &SessionRef) {
        if let Some(line) = self.lines().get(target) {
            for prompt in line.places.values() {
                let _the_owner_has_it_or_it_ended = prompt.apply(Event::SessionClosed);
            }
            line.moved.notify_waiters();
        }
    }
}

impl PlaceInLine {
    /// The prompt is on record. From here it can be cancelled.
    pub(crate) fn admitted(&self) {
        let _a_close_ended_it_already = self.prompt.apply(Event::Admitted);
        self.moved.notify_waiters();
    }

    fn is_first(&self) -> bool {
        self.line
            .lines()
            .get(&self.target)
            .and_then(|line| line.places.first_key_value())
            .is_none_or(|(first, _)| *first == self.ticket)
    }

    async fn turn(&self) {
        loop {
            let moved = self.moved.notified();
            if self.is_first() {
                return;
            }
            moved.await;
        }
    }
}

impl Drop for PlaceInLine {
    fn drop(&mut self) {
        let mut lines = self.line.lines();
        if let Some(line) = lines.get_mut(&self.target) {
            line.places.remove(&self.ticket);
            if line.places.is_empty() {
                lines.remove(&self.target);
            }
        }
        drop(lines);
        self.moved.notify_waiters();
    }
}

/// Why the owner did not get the prompt.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum NotSent<E> {
    /// A cancel or a close came first.
    Ended(PromptNotHandedOver),
    Failed(E),
}

/// Waits for the prompt's turn, loads its session, and hands the prompt to the session's owner.
/// `load` gets the place and keeps it until its load has ended. `hand_over` has to go through
/// [`WaitingPrompt::hand_over`]; what it answers when that says no is not used.
pub(crate) async fn load_then_hand_over<T, E, Load, Hand>(
    place: PlaceInLine,
    load: impl FnOnce(Arc<PlaceInLine>) -> Load,
    hand_over: impl FnOnce(Arc<WaitingPrompt>) -> Hand,
) -> Result<T, NotSent<E>>
where
    Load: Future<Output = Result<(), E>>,
    Hand: Future<Output = Result<T, E>>,
{
    let prompt = Arc::clone(&place.prompt);
    let place = Arc::new(place);
    let loaded = tokio::select! {
        biased;
        reason = prompt.ended_from_outside() => return Err(NotSent::Ended(reason)),
        loaded = async {
            place.turn().await;
            load(Arc::clone(&place)).await
        } => loaded,
    };
    let handed_over = match loaded {
        Ok(()) => hand_over(Arc::clone(&prompt)).await,
        Err(refused) => Err(refused),
    };
    handed_over.map_err(|refused| {
        let _already_ended = prompt.apply(Event::Refused);
        match *prompt.state.borrow() {
            State::Ended(
                reason @ (PromptNotHandedOver::Cancelled | PromptNotHandedOver::SessionClosed),
            ) => NotSent::Ended(reason),
            _ => NotSent::Failed(refused),
        }
    })
}

#[cfg(test)]
#[path = "prompts_before_load_test.rs"]
mod tests;
