use super::*;
use hegel::generators as gs;
use state_machine_core::check_state_machine_transitions;
use switchboard_harness_contracts::{
    AuthorizationTarget, DispatchAuthorization, DispatchResult, InputId, OwnerIncarnation,
    SessionGeneration, TransportRun, TurnId, TurnMembership,
};
use switchboard_harness_shared_mechanics::run_ledger::{HandOverCheck, HandOverCommit, RunLedger};
use uuid::Uuid;

#[test]
fn declared_moves_equal_the_complete_reducer_tables() {
    use LinkEvent as E;
    use LinkState as L;
    use RequestEvent as Q;
    use RequestState as R;
    use TurnEvent as A;
    use TurnState as T;
    check_state_machine_transitions::<CodexReconnectMachine>(
        [
            L::Connected,
            L::CheckingChild,
            L::Reconnecting,
            L::Resuming,
            L::HarnessGone,
        ]
        .into_iter()
        .flat_map(|s| [E::Cut, E::Alive, E::Gone, E::Opened, E::Failed, E::Loaded].map(|e| (s, e))),
    )
    .unwrap();
    check_state_machine_transitions::<PendingServerRequestMachine>(
        [R::Open, R::Decided, R::Closed]
            .into_iter()
            .flat_map(|s| [Q::Decide, Q::Close].map(|e| (s, e))),
    )
    .unwrap();
    check_state_machine_transitions::<PairedClientTurnMachine>(
        [T::Idle, T::RouterTurn, T::PairedClientTurn]
            .into_iter()
            .flat_map(|s| [A::Ours, A::Other, A::End].map(|e| (s, e))),
    )
    .unwrap();
}

#[derive(Default)]
struct Model {
    open: bool,
    running: Option<u64>,
    pending: std::collections::BTreeSet<u8>,
    settled: std::collections::BTreeSet<u8>,
    sent: Vec<u64>,
}
#[derive(Clone, Copy, Debug)]
enum Action {
    Open,
    Prompt,
    Steer,
    Stop,
    Request(u8),
    Answer(u8),
    Resolve(u8),
    Reconnect,
}
impl Model {
    fn apply(&mut self, action: Action, n: u64) {
        match action {
            Action::Open => self.open = true,
            Action::Prompt if self.open && self.running.is_none() => {
                self.running = Some(n);
                self.sent.push(n)
            }
            Action::Steer if self.running.is_some() => self.sent.push(n),
            Action::Stop => {
                self.running = None;
                self.settled.append(&mut self.pending);
            }
            Action::Request(id) if self.running.is_some() && !self.settled.contains(&id) => {
                self.pending.insert(id);
            }
            Action::Answer(id) | Action::Resolve(id) if self.pending.remove(&id) => {
                self.settled.insert(id);
            }
            Action::Prompt
            | Action::Steer
            | Action::Request(_)
            | Action::Answer(_)
            | Action::Resolve(_)
            | Action::Reconnect => {}
        }
    }
}
fn advance_request(slot: &mut RequestState, event: RequestEvent) -> bool {
    if let Ok((next, _)) = PendingServerRequestMachine::transition(slot, event) {
        *slot = next;
        true
    } else {
        false
    }
}
fn id(n: u64) -> Uuid {
    Uuid::from_u128(0x01900000000070008000000000000000 | u128::from(n))
}
#[derive(Debug, Default)]
struct ReducerReach {
    histories: usize,
    steps: usize,
    opens: usize,
    prompts: usize,
    steers: usize,
    stops: usize,
    new_requests: usize,
    decisions: usize,
    resolutions: usize,
    reconnects: usize,
}

#[test]
fn ledger_and_reducers_match_model_under_repeated_moves() {
    let mut reach = ReducerReach::default();
    hegel::Hegel::new(|case| exercise_reducers(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(300))
        .run();
    eprintln!("Reducer transitions {reach:?}");
}

fn exercise_reducers(case: &hegel::TestCase, reach: &mut ReducerReach) {
    let mut model = Model::default();
    let mut ledger = RunLedger::<u64>::default();
    let run = TransportRun {
        generation: SessionGeneration::from_number(1),
        incarnation: OwnerIncarnation(id(0)),
    };
    let mut link = LinkState::Connected;
    let mut turn = TurnState::Idle;
    let mut requests = std::collections::BTreeMap::new();
    let mut sent = Vec::new();
    for n in 1..=48_u64 {
        let key = case.draw(gs::integers::<u8>().max_value(5));
        let action = match case.draw(gs::integers::<u8>().max_value(7)) {
            0 => Action::Open,
            1 => Action::Prompt,
            2 => Action::Steer,
            3 => Action::Stop,
            4 => Action::Request(key),
            5 => Action::Answer(key),
            6 => Action::Resolve(key),
            _ => Action::Reconnect,
        };
        model.apply(action, n);
        match action {
            Action::Open if ledger.session_of(run).is_none() => {
                ledger.open_run(run, "fixture".into());
                assert!(ledger.activate_run(run));
                reach.opens += 1;
            }
            Action::Prompt | Action::Steer => {
                let fresh = matches!(action, Action::Prompt);
                let new_turn = fresh.then_some(TurnId(id(n)));
                if let Some(turn) = new_turn {
                    ledger.apply_membership(
                        run.incarnation,
                        TurnMembership::Provisional {
                            run: run.generation,
                            turn,
                        },
                    );
                }
                let target = if fresh {
                    AuthorizationTarget::NewTurn
                } else {
                    AuthorizationTarget::ExistingTurn {
                        turn: ledger.current_turn(run).unwrap_or(TurnId(id(n))),
                    }
                };
                let auth = DispatchAuthorization {
                    incarnation: run.incarnation,
                    run: run.generation,
                    input_id: InputId::new(id(n).to_string()).unwrap(),
                    authorization_seq: 1,
                    target,
                };
                if ledger.offer(auth.clone(), new_turn, n).is_ok()
                    && let Ok(HandOverCheck::Ready(ready)) = ledger.check_hand_over(&auth)
                    && let HandOverCommit::Send { frame, .. } = ready.commit(true)
                {
                    sent.push(frame);
                    if fresh {
                        assert!(turn.advance(TurnEvent::Ours));
                        reach.prompts += 1;
                    } else {
                        reach.steers += 1;
                    }
                    assert!(matches!(
                        ledger.check_hand_over(&auth),
                        Ok(HandOverCheck::Settled(DispatchResult::AlreadyTaken(_)))
                    ));
                }
            }
            Action::Stop => {
                if let Some(current) = ledger.current_turn(run) {
                    ledger.apply_membership(
                        run.incarnation,
                        TurnMembership::End {
                            run: run.generation,
                            turn: current,
                        },
                    );
                    assert!(turn.advance(TurnEvent::End));
                    reach.stops += 1;
                }
                for slot in requests.values_mut() {
                    let slot: &mut RequestState = slot;
                    let _closed = advance_request(slot, RequestEvent::Close);
                }
            }
            Action::Request(id) if turn == TurnState::RouterTurn => {
                requests.entry(id).or_insert_with(|| {
                    reach.new_requests += 1;
                    RequestState::Open
                });
            }
            Action::Answer(id) | Action::Resolve(id) => {
                if let Some(slot) = requests.get_mut(&id) {
                    let changed = advance_request(
                        slot,
                        if matches!(action, Action::Answer(_)) {
                            RequestEvent::Decide
                        } else {
                            RequestEvent::Close
                        },
                    );
                    if changed {
                        if matches!(action, Action::Answer(_)) {
                            reach.decisions += 1;
                        } else {
                            reach.resolutions += 1;
                        }
                    }
                }
            }
            Action::Reconnect if ledger.session_of(run).is_some() => {
                for event in [
                    LinkEvent::Cut,
                    LinkEvent::Alive,
                    LinkEvent::Opened,
                    LinkEvent::Loaded,
                ] {
                    assert!(link.advance(event))
                }
                reach.reconnects += 1;
            }
            Action::Open | Action::Request(_) | Action::Reconnect => {}
        }
        assert_eq!(
            ledger.current_turn(run),
            model.running.map(|n| TurnId(id(n)))
        );
        assert_eq!(sent, model.sent);
        assert_eq!(
            requests
                .iter()
                .filter_map(|(id, state)| (*state == RequestState::Open).then_some(*id))
                .collect::<std::collections::BTreeSet<_>>(),
            model.pending
        );
        reach.steps += 1;
    }
    reach.histories += 1;
}
