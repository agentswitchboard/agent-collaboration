//! A made-up agent behind [`CommandAgentPort`] and a stand-in for Central's list behind
//! [`CentralSessionCommandPort`]. The agent keeps one session's live state, which the test
//! scripts, and records every call with the turn that was running when the call arrived, so a
//! check can say what each request did at the agent. Neither reads any clock.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use switchboard_session_command_service::{
    AgentCapabilities, AgentLiveState, AgentPrompt, AgentTurn, CentralRefused,
    CentralSessionCommandPort, CommandAgentPort, ForkOutcome, ForkedChild, HubPlacement,
    PlacementOutcome, PortCall, RestoreOutcome, StopOutcome, TurnEnding,
};
use switchboard_session_events::{ProviderSessionEventHub, hub_session_for_log_key};
use switchboard_session_log::SessionLogKey;
use switchboard_session_payloads::{CommandRefusalCode, FirstSeenAtMs, ItemId, ItemOrder, TurnId};
use workspace_ids::{CentralSessionId, RequestId};

/// How the agent answers a start or a steer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Placement {
    /// It takes the prompt and the hub gives its user message the next place.
    Place,
    /// It refuses before any effect.
    Refuse(CommandRefusalCode),
    /// The next input cannot leave the session. Subsequent inputs can.
    NotNow(CommandRefusalCode),
    /// It takes the prompt, and its answer is lost on the way back.
    Lost,
}

/// One call the agent received.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentCall {
    Start {
        request_id: RequestId,
        turn_id: TurnId,
        text: String,
        running_at_call: Option<TurnId>,
    },
    Steer {
        request_id: RequestId,
        turn_id: TurnId,
        text: String,
        running_at_call: Option<TurnId>,
    },
    Interrupt {
        turn_id: TurnId,
        running_at_call: Option<TurnId>,
    },
    Restore,
    Fork {
        cut: Option<ItemId>,
    },
}

impl AgentCall {
    /// The request a prompt call carried.
    pub fn prompt_request(&self) -> Option<&RequestId> {
        match self {
            Self::Start { request_id, .. } | Self::Steer { request_id, .. } => Some(request_id),
            Self::Interrupt { .. } | Self::Restore | Self::Fork { .. } => None,
        }
    }
}

struct AgentScript {
    saved_refusal: Option<CommandRefusalCode>,
    reachable: bool,
    loaded: bool,
    running: Option<TurnId>,
    cancelling: bool,
    last_end: Option<(TurnId, TurnEnding)>,
    capabilities: AgentCapabilities,
    placement: Placement,
    /// Answers for the next starts and steers, before `placement` holds again.
    next_placements: VecDeque<Placement>,
    /// A steer the agent answers by starting this new turn instead (R65).
    steer_starts: Option<TurnId>,
    stop: StopOutcome,
    restore: RestoreOutcome,
    /// A turn the restored session is found running once the next restore completes.
    restore_begins: Option<TurnId>,
    forks: VecDeque<ForkOutcome>,
    next_place: u64,
    /// The item id and first sight the next placement answers instead of the prompt's own.
    answered_echo: Option<(ItemId, FirstSeenAtMs)>,
    steer_hub: Option<Arc<ProviderSessionEventHub>>,
    calls: Vec<AgentCall>,
    /// Every prompt handed to a start or a steer, whole.
    prompts: Vec<AgentPrompt>,
}

/// The made-up agent of one session.
pub struct MadeUpAgent {
    script: Mutex<AgentScript>,
    /// A hold the next live-state read waits on, so the command making it stays in flight
    /// under its session's owner until the test releases it.
    next_live_state_hold: Mutex<Option<Arc<CallHold>>>,
}

/// One agent call held in flight until the test releases it.
#[derive(Default)]
pub struct CallHold {
    held: AtomicBool,
    released: tokio::sync::Notify,
}

impl CallHold {
    /// Whether the held call has arrived and is waiting.
    pub fn is_held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// Lets the held call answer.
    pub fn release(&self) {
        self.released.notify_one();
    }

    /// Waits, without any clock, until the held call has arrived.
    pub async fn arrived(&self) {
        while !self.is_held() {
            tokio::task::yield_now().await;
        }
    }

    async fn hold(&self) {
        self.held.store(true, Ordering::SeqCst);
        self.released.notified().await;
    }
}

impl Default for MadeUpAgent {
    fn default() -> Self {
        Self::with_first_place(1)
    }
}

impl MadeUpAgent {
    /// An idle, loaded agent that can steer and fork, and gives places from `first_place`.
    pub fn with_first_place(first_place: u64) -> Self {
        Self {
            script: Mutex::new(AgentScript {
                saved_refusal: None,
                reachable: true,
                loaded: true,
                running: None,
                cancelling: false,
                last_end: None,
                capabilities: AgentCapabilities {
                    steer: true,
                    fork: true,
                },
                placement: Placement::Place,
                next_placements: VecDeque::new(),
                steer_starts: None,
                stop: StopOutcome::Sent,
                restore: RestoreOutcome::Restored,
                restore_begins: None,
                forks: VecDeque::new(),
                next_place: first_place,
                answered_echo: None,
                steer_hub: None,
                calls: Vec::new(),
                prompts: Vec::new(),
            }),
            next_live_state_hold: Mutex::new(None),
        }
    }

    /// The next live-state read waits until the returned hold is released; the reads after it
    /// answer at once.
    pub fn hold_next_live_state(&self) -> Arc<CallHold> {
        let hold = Arc::new(CallHold::default());
        *self
            .next_live_state_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&hold));
        hold
    }

    fn script(&self) -> MutexGuard<'_, AgentScript> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_capabilities(&self, steer: bool, fork: bool) {
        self.script().capabilities = AgentCapabilities { steer, fork };
    }

    pub fn set_loaded(&self, loaded: bool) {
        self.script().loaded = loaded;
    }

    pub fn refuse_new_work(&self, reason: CommandRefusalCode) {
        self.script().saved_refusal = Some(reason);
    }

    pub fn set_placement(&self, placement: Placement) {
        self.script().placement = placement;
    }

    /// The next starts and steers get these answers, one each and in this order.
    pub fn answer_next(&self, placements: impl IntoIterator<Item = Placement>) {
        self.script().next_placements.extend(placements);
    }

    /// Whether every scripted answer was used.
    pub fn answered_all(&self) -> bool {
        self.script().next_placements.is_empty()
    }

    /// The next placement answers as the hub does for an echo it placed first: the message is
    /// known by the echo's `item_id` and keeps the echo's `first_seen_at_ms`.
    pub fn answer_echo_once(&self, item_id: ItemId, first_seen_at_ms: FirstSeenAtMs) {
        self.script().answered_echo = Some((item_id, first_seen_at_ms));
    }

    pub fn place_next_steer_in_hub(&self, hub: Arc<ProviderSessionEventHub>) {
        self.script().steer_hub = Some(hub);
    }

    pub fn set_steer_starts(&self, turn: Option<TurnId>) {
        self.script().steer_starts = turn;
    }

    pub fn set_stop(&self, stop: StopOutcome) {
        self.script().stop = stop;
    }

    pub fn set_restore(&self, restore: RestoreOutcome) {
        self.script().restore = restore;
    }

    /// The next restore finds the session running `turn_id`, as a session restored with a turn
    /// already under way would be.
    pub fn restore_begins_turn(&self, turn_id: TurnId) {
        self.script().restore_begins = Some(turn_id);
    }

    /// The answer the next fork gets; a fork with nothing scripted is unsupported.
    pub fn script_fork(&self, outcome: ForkOutcome) {
        self.script().forks.push_back(outcome);
    }

    /// A turn begins at the agent without the Router (another screen, the agent itself).
    pub fn begin_turn(&self, turn_id: TurnId) {
        let mut script = self.script();
        script.last_end = None;
        script.cancelling = false;
        script.running = Some(turn_id);
    }

    /// Another client stops the running turn; the command owner hears nothing of it.
    pub fn begin_external_stop(&self) {
        let mut script = self.script();
        assert!(script.running.is_some());
        script.cancelling = true;
    }

    /// An explicit ending wins over the usual outcome of a stop.
    pub fn end_turn(&self) -> Option<TurnId> {
        let mut script = self.script();
        let ended = script.running.take();
        if let Some(turn) = &ended {
            let cancelled = std::mem::take(&mut script.cancelling);
            if script.last_end.as_ref().is_none_or(|(id, _)| id != turn) {
                let ending = if cancelled {
                    TurnEnding::Cancelled
                } else {
                    TurnEnding::Finished
                };
                script.last_end = Some((turn.clone(), ending));
            }
        }
        ended
    }

    pub fn remember_end(&self, turn: TurnId, ending: TurnEnding) {
        self.script().last_end = Some((turn, ending));
    }

    pub fn running(&self) -> Option<TurnId> {
        self.script().running.clone()
    }

    pub fn calls(&self) -> Vec<AgentCall> {
        self.script().calls.clone()
    }

    pub fn call_count(&self) -> usize {
        self.script().calls.len()
    }

    /// How many starts and steers carried `request_id`.
    pub fn prompt_calls_for(&self, request_id: &RequestId) -> usize {
        self.script()
            .calls
            .iter()
            .filter(|call| call.prompt_request() == Some(request_id))
            .count()
    }

    /// The prompt a start or steer carrying `request_id` was handed.
    pub fn prompt_for(&self, request_id: &RequestId) -> Option<AgentPrompt> {
        self.script()
            .prompts
            .iter()
            .find(|prompt| prompt.request_id == *request_id)
            .cloned()
    }

    pub fn interrupts(&self) -> usize {
        self.script()
            .calls
            .iter()
            .filter(|call| matches!(call, AgentCall::Interrupt { .. }))
            .count()
    }

    pub fn forks(&self) -> usize {
        self.script()
            .calls
            .iter()
            .filter(|call| matches!(call, AgentCall::Fork { .. }))
            .count()
    }

    /// How the call that arrived now is answered; a hand-back is answered once.
    fn next_placement(script: &mut AgentScript) -> Placement {
        if let Some(scripted) = script.next_placements.pop_front() {
            return scripted;
        }
        let placement = script.placement;
        if matches!(placement, Placement::NotNow(_)) {
            script.placement = Placement::Place;
        }
        placement
    }

    /// The next place, under the prompt's own item id and first sight unless the test named
    /// the echo's the hub answers instead, as it does for an echo placed before the Router's
    /// message (R25).
    fn place(script: &mut AgentScript, turn_id: TurnId, prompt: &AgentPrompt) -> PlacementOutcome {
        let place = ItemOrder::from(script.next_place);
        script.next_place += 1;
        let (item_id, first_seen_at_ms) = script
            .answered_echo
            .take()
            .unwrap_or_else(|| (prompt.item_id.clone(), prompt.user_message.first_seen_at_ms));
        PlacementOutcome::Placed(HubPlacement {
            turn_id,
            place,
            live_place: place,
            item_id,
            first_seen_at_ms,
        })
    }
}

impl MadeUpAgent {
    /// The session's live state now; `None` when the agent cannot be reached.
    fn current_live_state(&self) -> Option<AgentLiveState> {
        let script = self.script();
        script.reachable.then(|| AgentLiveState {
            last_ended: script.last_end.clone(),
            loaded: script.loaded,
            turn: match script.running.clone() {
                None => AgentTurn::Idle,
                Some(turn) if script.cancelling => AgentTurn::Stopping(turn),
                Some(turn) => AgentTurn::Running(turn),
            },
            capabilities: script.capabilities,
        })
    }
}

fn ready<'call, Answer: Send + 'call>(answer: Answer) -> PortCall<'call, Answer> {
    Box::pin(std::future::ready(answer))
}

impl CommandAgentPort for MadeUpAgent {
    fn check_saved_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Result<(), CommandRefusalCode>> {
        ready(self.script().saved_refusal.map_or(Ok(()), Err))
    }

    fn live_state<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, Option<AgentLiveState>> {
        let hold = self
            .next_live_state_hold
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(hold) = hold {
            // The held call answers with the state as it is once released.
            return Box::pin(async move {
                hold.hold().await;
                self.current_live_state()
            });
        }
        ready(self.current_live_state())
    }

    fn start_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        let mut script = self.script();
        let running_at_call = script.running.clone();
        if !script.loaded {
            return ready(PlacementOutcome::NotNow(
                CommandRefusalCode::HistoryNotRestored,
            ));
        }
        let answer = match Self::next_placement(&mut script) {
            Placement::Place => {
                script.running = Some(turn_id.clone());
                Self::place(&mut script, turn_id.clone(), prompt)
            }
            Placement::Refuse(reason) => PlacementOutcome::Refused(reason),
            Placement::NotNow(reason) => return ready(PlacementOutcome::NotNow(reason)),
            Placement::Lost => {
                script.running = Some(turn_id.clone());
                PlacementOutcome::Lost
            }
        };
        script.prompts.push(prompt.clone());
        script.calls.push(AgentCall::Start {
            request_id: prompt.request_id.clone(),
            turn_id: turn_id.clone(),
            text: prompt.text.clone(),
            running_at_call,
        });
        ready(answer)
    }

    fn steer_turn<'call>(
        &'call self,
        session: &'call SessionLogKey,
        turn_id: &'call TurnId,
        prompt: &'call AgentPrompt,
    ) -> PortCall<'call, PlacementOutcome> {
        let mut script = self.script();
        let running_at_call = script.running.clone();
        let placement = Self::next_placement(&mut script);
        let answer = match (placement, script.steer_starts.clone()) {
            (Placement::Place, Some(new_turn)) => {
                script.running = Some(new_turn.clone());
                Self::place(&mut script, new_turn, prompt)
            }
            (Placement::Place, None) if running_at_call.as_ref() == Some(turn_id) => {
                if let Some(hub) = script.steer_hub.take() {
                    return Box::pin(async move {
                        let board = hub_session_for_log_key(session).expect("hub session");
                        let placed = hub
                            .place_router_user_message_live(
                                &board,
                                prompt.router_message(turn_id.clone()),
                            )
                            .await
                            .expect("hub placement");
                        PlacementOutcome::Placed(HubPlacement::from_hub(turn_id.clone(), placed))
                    });
                }
                Self::place(&mut script, turn_id.clone(), prompt)
            }
            (Placement::Place, None) => PlacementOutcome::Refused(CommandRefusalCode::TurnEnded),
            (Placement::Refuse(reason), _) => PlacementOutcome::Refused(reason),
            (Placement::NotNow(reason), _) => return ready(PlacementOutcome::NotNow(reason)),
            (Placement::Lost, _) => PlacementOutcome::Lost,
        };
        script.prompts.push(prompt.clone());
        script.calls.push(AgentCall::Steer {
            request_id: prompt.request_id.clone(),
            turn_id: turn_id.clone(),
            text: prompt.text.clone(),
            running_at_call,
        });
        ready(answer)
    }

    fn interrupt_turn<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        turn_id: &'call TurnId,
    ) -> PortCall<'call, StopOutcome> {
        let mut script = self.script();
        let running_at_call = script.running.clone();
        script.calls.push(AgentCall::Interrupt {
            turn_id: turn_id.clone(),
            running_at_call,
        });
        if script.stop != StopOutcome::Sent {
            return ready(script.stop);
        }
        // The owner refuses a second cancel of a turn it is already cancelling.
        let running = script.running.is_some();
        if std::mem::replace(&mut script.cancelling, running) {
            return ready(StopOutcome::AlreadyStopping);
        }
        ready(StopOutcome::Sent)
    }

    fn restore_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
    ) -> PortCall<'call, RestoreOutcome> {
        let mut script = self.script();
        script.calls.push(AgentCall::Restore);
        if script.restore == RestoreOutcome::Restored {
            script.loaded = true;
            if let Some(turn_id) = script.restore_begins.take() {
                script.running = Some(turn_id);
            }
        }
        ready(script.restore)
    }

    fn fork_session<'call>(
        &'call self,
        _session: &'call SessionLogKey,
        cut: Option<&'call ItemId>,
    ) -> PortCall<'call, ForkOutcome> {
        let mut script = self.script();
        script.calls.push(AgentCall::Fork { cut: cut.cloned() });
        let answer = script.forks.pop_front().unwrap_or(ForkOutcome::Unsupported);
        ready(answer)
    }
}

/// A stand-in for Central's list and registry: it can refuse a number of title publishes, and
/// it records every title it took and every fork it registered.
#[derive(Default)]
pub struct StandInCentral {
    state: Mutex<CentralState>,
}

#[derive(Default)]
struct CentralState {
    refuse_publishes: u32,
    publish_attempts: u32,
    titles: Vec<(SessionLogKey, String)>,
    registrations: Vec<ForkedChild>,
    refuse_registrations: bool,
}

impl StandInCentral {
    fn state(&self) -> MutexGuard<'_, CentralState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next `count` publishes are refused.
    pub fn refuse_next_publishes(&self, count: u32) {
        self.state().refuse_publishes = count;
    }

    pub fn refuse_registrations(&self, refuse: bool) {
        self.state().refuse_registrations = refuse;
    }

    pub fn publish_attempts(&self) -> u32 {
        self.state().publish_attempts
    }

    /// The title Central's list holds for `session`, if any.
    pub fn title_of(&self, session: &SessionLogKey) -> Option<String> {
        self.state()
            .titles
            .iter()
            .rev()
            .find(|(key, _)| key == session)
            .map(|(_, title)| title.clone())
    }

    pub fn registrations(&self) -> Vec<ForkedChild> {
        self.state().registrations.clone()
    }
}

impl CentralSessionCommandPort for StandInCentral {
    fn publish_title<'call>(
        &'call self,
        session: &'call SessionLogKey,
        title: &'call str,
    ) -> PortCall<'call, Result<(), CentralRefused>> {
        let mut state = self.state();
        state.publish_attempts += 1;
        let answer = if state.refuse_publishes > 0 {
            state.refuse_publishes -= 1;
            Err(CentralRefused("the list is unavailable".to_owned()))
        } else {
            state.titles.push((session.clone(), title.to_owned()));
            Ok(())
        };
        ready(answer)
    }

    fn register_forked_session<'call>(
        &'call self,
        child: &'call ForkedChild,
    ) -> PortCall<'call, Result<CentralSessionId, CentralRefused>> {
        let mut state = self.state();
        let answer = if state.refuse_registrations {
            Err(CentralRefused("registration refused".to_owned()))
        } else {
            state.registrations.push(child.clone());
            let number = state.registrations.len();
            format!("01a22cde-9655-7901-9dfd-3bd58f3b3{number:03x}")
                .parse()
                .map_err(|_| CentralRefused("no id".to_owned()))
        };
        ready(answer)
    }
}
