//! Drives the pure transition until the next external input or terminal receipt.
use crate::machine::{
    ManualAccountSwitchMachine, SwitchEffect as Effect, SwitchEvent as Event, SwitchRequest,
    SwitchState as State,
};
use switchboard_session_payloads::session_account::SessionAccountSwitchOutcome as Outcome;

pub enum DispatchResult {
    Follow(Event),
    Return(Outcome),
    Waiting,
}

pub trait SwitchEffectsPort {
    fn dispatch(
        &self,
        state: &State,
        next: &State,
        submitted: Option<&SwitchRequest>,
        effects: Vec<Effect>,
    ) -> impl Future<Output = Option<DispatchResult>> + Send;
}

pub struct EffectRunner;
impl EffectRunner {
    pub async fn run(
        port: &impl SwitchEffectsPort,
        mut state: State,
        mut event: Event,
    ) -> Option<Outcome> {
        loop {
            let submitted = match &event {
                Event::SwitchRequested { request, .. } => Some(request.clone()),
                _ => None,
            };
            let (next, effects) = ManualAccountSwitchMachine::transition(state.clone(), event);
            match port
                .dispatch(&state, &next, submitted.as_ref(), effects)
                .await?
            {
                DispatchResult::Follow(step) => {
                    state = next;
                    event = step;
                }
                DispatchResult::Return(outcome) => return Some(outcome),
                DispatchResult::Waiting => {
                    let (request, phase) = next.active()?;
                    let switch_id = request.switch_id.to_string();
                    return Some(match &next {
                        State::RollbackPending { last_error, .. } => Outcome::RollbackPending {
                            switch_id,
                            reason: last_error.clone(),
                        },
                        _ => Outcome::Accepted {
                            switch_id,
                            phase,
                            warnings: request.warnings.clone(),
                        },
                    });
                }
            }
        }
    }
}
