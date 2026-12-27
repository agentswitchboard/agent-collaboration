#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! T-0185's waiting rule against a small agent that refuses a message while one
//! of its asks is open, as agy does, and whose harness reports can overtake
//! each other. In every history an ask is told at most once and only after its
//! own answer, a replaced run is told nothing more, a refusal is not retried
//! before a turn ended or the asks came down to none, and nothing is lost while
//! the run lives.

use std::collections::BTreeSet;

use hegel::generators as gs;

use super::{
    AttemptEnding, MAX_LISTED_NOTES, MessagePlacement, NoteKept, RunView, UnansweredAskBatch,
    UnansweredAskNotes, WatcherStep,
};
use crate::session_turn_machine::TurnId;

const SESSION: &str = "session";
const FIRST_RUN: u8 = 1;
const REPLACEMENT_RUN: u8 = 2;

type Notes = UnansweredAskNotes<&'static str, u8, u32>;

fn turn(number: u128) -> TurnId {
    TurnId(uuid::Uuid::from_u128(number))
}

fn running(number: u128) -> RunView {
    RunView {
        turn: Some(turn(number)),
        last_ended: None,
        takes_message: true,
    }
}

fn sent(step: WatcherStep<u32>) -> (UnansweredAskBatch<u32>, MessagePlacement) {
    let WatcherStep::Send { batch, placement } = step else {
        panic!("expected a message, got {step:?}");
    };
    (batch, placement)
}

#[test]
fn a_note_goes_into_the_running_turn_and_opens_a_turn_on_an_idle_run() {
    for (view, expected) in [
        (running(1), MessagePlacement::IntoTurn(turn(1))),
        (
            RunView {
                turn: None,
                last_ended: Some(turn(1)),
                takes_message: true,
            },
            MessagePlacement::NewTurn,
        ),
    ] {
        // Arrange
        let mut notes = Notes::default();
        assert_eq!(
            notes.ask_ended(&SESSION, FIRST_RUN, 7),
            NoteKept::StartWatcher
        );

        // Act
        let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, view));
        notes.settle(
            &SESSION,
            FIRST_RUN,
            batch.clone(),
            AttemptEnding::PerhapsTaken,
        );

        // Assert
        assert_eq!((batch.listed(), batch.more()), (&[7][..], 0));
        assert_eq!(placement, expected);
        assert_eq!(
            notes.next_step(&SESSION, FIRST_RUN, view),
            WatcherStep::Stop
        );
    }
}

#[test]
fn a_note_waits_while_another_ask_is_open_and_an_older_count_changes_nothing() {
    // Arrange: one ask ended while another is still open.
    let mut notes = Notes::default();
    notes.open_asks(&SESSION, FIRST_RUN, 2, 2);
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    notes.open_asks(&SESSION, FIRST_RUN, 1, 5);

    // Act and assert: a count taken earlier arrives late and is ignored.
    notes.open_asks(&SESSION, FIRST_RUN, 0, 3);
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Wait
    );
    notes.open_asks(&SESSION, FIRST_RUN, 0, 6);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), [1]);
}

#[test]
fn a_run_that_takes_no_message_now_keeps_the_note() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let cancelling = RunView {
        takes_message: false,
        ..running(1)
    };
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, cancelling),
        WatcherStep::Wait
    );
    let _sent = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
}

#[test]
fn a_refused_message_waits_for_the_turns_end_and_an_idle_one_for_the_next_end() {
    // Arrange: refused inside turn 1.
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);
    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Wait
    );

    // Act: turn 1 ends, and the idle attempt is refused too.
    let after = |ended| RunView {
        turn: None,
        last_ended: Some(turn(ended)),
        takes_message: true,
    };
    let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, after(1)));
    assert_eq!(placement, MessagePlacement::NewTurn);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);

    // Assert: neither the same idle run nor a started turn asks again, its end does.
    for view in [
        after(1),
        RunView {
            turn: Some(turn(2)),
            ..after(1)
        },
    ] {
        assert_eq!(
            notes.next_step(&SESSION, FIRST_RUN, view),
            WatcherStep::Wait
        );
    }
    let _sent = sent(notes.next_step(&SESSION, FIRST_RUN, after(2)));
}

#[test]
fn asks_cleared_while_a_refused_message_was_out_let_it_be_tried_again() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    // A new ask made the agent refuse, and ended before the refusal was recorded.
    notes.open_asks(&SESSION, FIRST_RUN, 1, 1);
    notes.open_asks(&SESSION, FIRST_RUN, 0, 2);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);

    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), [1]);
}

#[test]
fn one_message_lists_eight_asks_and_counts_the_rest_also_after_a_refusal() {
    let mut notes = Notes::default();
    for id in 0..10 {
        let _kept = notes.ask_ended(&SESSION, FIRST_RUN, id);
    }
    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 10);
    notes.settle(&SESSION, FIRST_RUN, batch, AttemptEnding::NotTaken);
    notes.open_asks(&SESSION, FIRST_RUN, 0, 1);

    let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, running(1)));
    assert_eq!(batch.listed(), (0..8).collect::<Vec<_>>());
    assert_eq!(batch.more(), 3);
}

#[test]
fn a_replaced_run_is_told_nothing_and_a_late_note_for_it_is_stale() {
    let mut notes = Notes::default();
    let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
    notes.open_asks(&SESSION, REPLACEMENT_RUN, 1, 1);

    assert_eq!(
        notes.next_step(&SESSION, FIRST_RUN, running(1)),
        WatcherStep::Stop
    );
    assert_eq!(notes.ask_ended(&SESSION, FIRST_RUN, 2), NoteKept::Stale);
    notes.discard(&SESSION, FIRST_RUN);
    assert_eq!(
        notes.ask_ended(&SESSION, REPLACEMENT_RUN, 3),
        NoteKept::StartWatcher
    );
    assert_eq!(
        notes.next_step(&SESSION, REPLACEMENT_RUN, running(1)),
        WatcherStep::Wait
    );
}

#[test]
fn an_idle_run_is_tried_again_when_the_cause_of_the_refusal_is_over() {
    let idle = RunView {
        turn: None,
        last_ended: Some(turn(1)),
        takes_message: true,
    };
    type Report = fn(&mut Notes);
    let released: Report = |notes| notes.hold_released(&SESSION, FIRST_RUN);
    let changed: Report = |notes| notes.run_changed(&SESSION, FIRST_RUN);
    for (ending, other, end_of_cause) in [
        (AttemptEnding::HeldByEarlierSend, changed, released),
        (AttemptEnding::RunBusy, released, changed),
    ] {
        for during_the_attempt in [false, true] {
            // Arrange
            let mut notes = Notes::default();
            let _kept = notes.ask_ended(&SESSION, FIRST_RUN, 1);
            let (batch, _) = sent(notes.next_step(&SESSION, FIRST_RUN, idle));

            // Act
            other(&mut notes);
            if during_the_attempt {
                end_of_cause(&mut notes);
                notes.settle(&SESSION, FIRST_RUN, batch, ending);
            } else {
                notes.settle(&SESSION, FIRST_RUN, batch, ending);
                other(&mut notes);
                let waits = notes.next_step(&SESSION, FIRST_RUN, idle);
                assert_eq!(waits, WatcherStep::Wait, "{ending:?}");
                end_of_cause(&mut notes);
            }

            // Assert
            let (batch, placement) = sent(notes.next_step(&SESSION, FIRST_RUN, idle));
            assert_eq!(batch.listed(), [1]);
            assert_eq!(placement, MessagePlacement::NewTurn);
        }
    }
}

/// What the generated histories must have reached for their invariants to mean
/// something.
#[derive(Debug, Default)]
struct Reached {
    refused_by_an_unreported_ask: usize,
    late_count: usize,
    replaced_with_notes: usize,
    ended_with_notes: usize,
    held_back: usize,
    held_when_tried: usize,
    released_during_the_try: usize,
    busy_when_idle: usize,
    into_turn: usize,
    new_turn: usize,
    counted_past_the_list: usize,
}

/// The agent with its harness, stated without the policy.
struct Agent {
    run: u8,
    open: BTreeSet<u32>,
    turn: Option<u128>,
    last_ended: Option<u128>,
    /// No cancel, setting change or queued prompt is in the way.
    takes_message: bool,
    /// An earlier send holds the session, which its view doesn't show.
    held: bool,
    next_ask: u32,
    next_turn: u128,
    order: u64,
    /// Counts taken but not yet delivered: `(run, open, order)`.
    counts: Vec<(u8, usize, u64)>,
    newest_delivered: u64,
}

impl Agent {
    fn count(&mut self) {
        self.order += 1;
        self.counts.push((self.run, self.open.len(), self.order));
    }

    fn view(&self) -> RunView {
        RunView {
            turn: self.turn.map(turn),
            last_ended: self.last_ended.map(turn),
            takes_message: self.takes_message,
        }
    }
}

struct Attempted {
    run: u8,
    batch: UnansweredAskBatch<u32>,
    taken: bool,
    ending: AttemptEnding,
}

#[test]
fn generated_histories_tell_each_ask_once_and_lose_none() {
    let mut reached = Reached::default();
    use std::hash::{BuildHasher, RandomState};
    let seed = RandomState::new().hash_one("unanswered asks");
    eprintln!("unanswered asks seed={seed:#x}");
    // Keep each Hegel invocation on the same path throughout shrinking.
    for (part, cases, close) in [(0, 580, None), (1, 10, Some(false)), (2, 10, Some(true))] {
        hegel::Hegel::new(|case| history(&case, &mut reached, close))
            .settings(
                hegel::Settings::new()
                    .test_cases(cases)
                    .seed(Some(seed ^ part)),
            )
            .run();
    }
    eprintln!("unanswered asks reach {reached:?}");

    assert!(reached.refused_by_an_unreported_ask >= 5, "{reached:?}");
    assert!(reached.late_count >= 5, "{reached:?}");
    assert!(reached.replaced_with_notes >= 5, "{reached:?}");
    assert!(reached.ended_with_notes >= 5, "{reached:?}");
    assert!(reached.held_back >= 5, "{reached:?}");
    assert!(reached.held_when_tried >= 5, "{reached:?}");
    assert!(reached.released_during_the_try >= 5, "{reached:?}");
    assert!(reached.busy_when_idle >= 5, "{reached:?}");
    assert!(reached.into_turn >= 5, "{reached:?}");
    assert!(reached.new_turn >= 5, "{reached:?}");
    assert!(reached.counted_past_the_list >= 5, "{reached:?}");
}

fn history(case: &hegel::TestCase, reached: &mut Reached, retire: Option<bool>) {
    // Arrange
    let mut notes = Notes::default();
    let mut agent = Agent {
        run: FIRST_RUN,
        open: BTreeSet::new(),
        turn: Some(1),
        last_ended: None,
        takes_message: true,
        held: false,
        next_ask: 0,
        next_turn: 2,
        order: 0,
        counts: Vec::new(),
        newest_delivered: 0,
    };
    // Asks of the live run that ended without an answer, and how many of them
    // sent messages accounted for.
    let mut ended = BTreeSet::new();
    let mut told = BTreeSet::new();
    let mut told_count = 0;
    let mut out: Option<Attempted> = None;
    // Why the last attempt was refused, until something ends that cause.
    let mut refused_for: Option<AttemptEnding> = None;
    let steps = case.draw(
        gs::integers::<usize>()
            .min_value(if retire.is_some() { 12 } else { 1 })
            .max_value(120),
    );

    // Build an overflowing batch with overtaking reports. The first send
    // meets an unreported ask, the next a hold released during delivery.
    // End the turn before trying the retained batch against a busy idle run.
    if retire.is_some() {
        let burst = case.draw(gs::integers::<u32>().min_value(9).max_value(24));
        for id in 0..burst {
            agent.open.insert(id);
            agent.count();
            agent.open.remove(&id);
            agent.count();
            ended.insert(id);
            assert_ne!(notes.ask_ended(&SESSION, agent.run, id), NoteKept::Stale);
        }
        agent.takes_message = false;
        agent.open.insert(burst);
        agent.next_ask = burst + 1;
        agent.count();
        let clear = agent.counts.len() - 2;
        deliver_count(&mut notes, &mut agent, clear, &mut refused_for, reached);
        let stale = case.draw(gs::integers::<usize>().max_value(clear - 1));
        deliver_count(&mut notes, &mut agent, stale, &mut refused_for, reached);
    }

    // The generated tail uses the same attempt and settlement oracle.
    let mut retiring = retire;
    for _ in 0..steps {
        let action = if retiring.is_some() {
            if !agent.takes_message {
                12
            } else if out.is_some() && agent.held {
                9 // release before settling
            } else if out.is_some() {
                12 // settle
            } else if refused_for == Some(AttemptEnding::NotTaken) {
                agent.open.clear();
                agent.count();
                let newest = agent.counts.len() - 1;
                deliver_count(&mut notes, &mut agent, newest, &mut refused_for, reached);
                agent.held = true;
                12
            } else if refused_for == Some(AttemptEnding::RunBusy) {
                7
            } else if agent.open.is_empty() && agent.turn.is_some() {
                6
            } else {
                12
            }
        } else {
            case.draw(gs::integers::<u8>().max_value(13))
        };
        match action {
            0 | 1 => {
                let burst = if case.draw(gs::booleans()) { 1 } else { 5 };
                for _ in 0..burst {
                    agent.open.insert(agent.next_ask);
                    agent.next_ask += 1;
                    agent.count();
                }
            }
            2 | 3 => {
                let refused_by_a_person = case.draw(gs::booleans());
                let burst = if case.draw(gs::booleans()) { 1 } else { 5 };
                for _ in 0..burst {
                    let Some(id) = agent.open.pop_first() else {
                        break;
                    };
                    agent.count();
                    if !refused_by_a_person {
                        ended.insert(id);
                        assert_ne!(notes.ask_ended(&SESSION, agent.run, id), NoteKept::Stale);
                    }
                }
            }
            4 | 5 => {
                if !agent.counts.is_empty() {
                    let at = case.draw(
                        gs::integers::<usize>().max_value(agent.counts.len().saturating_sub(1)),
                    );
                    deliver_count(&mut notes, &mut agent, at, &mut refused_for, reached);
                }
            }
            6 => {
                if let Some(turn) = agent.turn.take() {
                    agent.last_ended = Some(turn);
                    refused_for = None;
                } else {
                    agent.turn = Some(agent.next_turn);
                    agent.next_turn += 1;
                }
            }
            7 => {
                if retiring.is_some() || case.draw(gs::integers::<u8>().max_value(9)) == 0 {
                    // The run is closed, as its watcher sees it, or replaced under it.
                    let closed = retiring.take().unwrap_or_else(|| case.draw(gs::booleans()));
                    if ended.len() > told_count {
                        if closed {
                            reached.ended_with_notes += 1;
                        } else {
                            reached.replaced_with_notes += 1;
                        }
                    }
                    if closed {
                        notes.discard(&SESSION, agent.run);
                        assert_eq!(
                            notes.next_step(&SESSION, agent.run, agent.view()),
                            WatcherStep::Stop
                        );
                    }
                    agent.run += 1;
                    agent.open.clear();
                    agent.turn = None;
                    agent.last_ended = None;
                    agent.held = false;
                    if !closed {
                        agent.count();
                    }
                    ended.clear();
                    told.clear();
                    told_count = 0;
                    refused_for = None;
                }
            }
            8 => agent.takes_message = !agent.takes_message,
            9 if !agent.held => agent.held = true,
            9 => {
                agent.held = false;
                if out.is_some() {
                    reached.released_during_the_try += 1;
                }
                release(&mut notes, &agent, &mut refused_for);
            }
            // Another session's send is over: it may only cost a try.
            10 => release(&mut notes, &agent, &mut refused_for),
            11 => run_changed(&mut notes, &agent, &mut refused_for),
            _ => {
                if let Some(attempt) = out.take() {
                    let live = attempt.run == agent.run;
                    if live && attempt.taken {
                        told_count += attempt.batch.listed().len() + attempt.batch.more();
                    }
                    notes.settle(&SESSION, attempt.run, attempt.batch, attempt.ending);
                } else {
                    out = attempt(
                        || {
                            if retiring.is_some() {
                                1
                            } else {
                                case.draw(gs::integers::<u8>().max_value(7))
                            }
                        },
                        &mut notes,
                        &agent,
                        &ended,
                        &mut told,
                        &mut refused_for,
                        reached,
                    );
                    if retiring.is_some() {
                        agent.takes_message = true;
                    }
                }
            }
        }
    }

    // Assert: once the run is ready, everything that ended without an answer was
    // told, and nothing twice.
    if let Some(attempt) = out.take() {
        if attempt.run == agent.run && attempt.taken {
            told_count += attempt.batch.listed().len() + attempt.batch.more();
        }
        notes.settle(&SESSION, attempt.run, attempt.batch, attempt.ending);
    }
    agent.takes_message = true;
    if !agent.open.is_empty() {
        agent.open.clear();
        agent.count();
    }
    while !agent.counts.is_empty() {
        deliver_count(&mut notes, &mut agent, 0, &mut refused_for, reached);
    }
    // Only the end of the refusal's own cause: nothing else comes to an idle run.
    match refused_for {
        None | Some(AttemptEnding::PerhapsTaken) => {}
        Some(AttemptEnding::HeldByEarlierSend) => release(&mut notes, &agent, &mut refused_for),
        Some(AttemptEnding::RunBusy) => run_changed(&mut notes, &agent, &mut refused_for),
        Some(AttemptEnding::NotTaken) => {
            agent.last_ended = agent.turn.take().or(Some(agent.next_turn));
        }
    }
    if let WatcherStep::Send { batch, .. } = notes.next_step(&SESSION, agent.run, agent.view()) {
        for id in batch.listed() {
            assert!(told.insert(*id), "ask {id} told twice");
        }
        told_count += batch.listed().len() + batch.more();
        notes.settle(&SESSION, agent.run, batch, AttemptEnding::PerhapsTaken);
    }
    assert_eq!(told_count, ended.len());
    assert_eq!(
        notes.next_step(&SESSION, agent.run, agent.view()),
        WatcherStep::Stop
    );
}

fn release(notes: &mut Notes, agent: &Agent, refused_for: &mut Option<AttemptEnding>) {
    notes.hold_released(&SESSION, agent.run);
    if *refused_for == Some(AttemptEnding::HeldByEarlierSend) {
        *refused_for = None;
    }
}

fn run_changed(notes: &mut Notes, agent: &Agent, refused_for: &mut Option<AttemptEnding>) {
    notes.run_changed(&SESSION, agent.run);
    if *refused_for == Some(AttemptEnding::RunBusy) {
        *refused_for = None;
    }
}

fn deliver_count(
    notes: &mut Notes,
    agent: &mut Agent,
    at: usize,
    refused_for: &mut Option<AttemptEnding>,
    reached: &mut Reached,
) {
    let (run, open, order) = agent.counts.remove(at);
    if order < agent.newest_delivered {
        reached.late_count += 1;
    } else {
        agent.newest_delivered = order;
        if open == 0 && run == agent.run {
            *refused_for = None;
        }
    }
    notes.open_asks(&SESSION, run, open, order);
}

fn attempt(
    draw_response: impl FnOnce() -> u8,
    notes: &mut Notes,
    agent: &Agent,
    ended: &BTreeSet<u32>,
    told: &mut BTreeSet<u32>,
    refused_for: &mut Option<AttemptEnding>,
    reached: &mut Reached,
) -> Option<Attempted> {
    let WatcherStep::Send { batch, placement } = notes.next_step(&SESSION, agent.run, agent.view())
    else {
        if !agent.takes_message && ended.len() > told.len() {
            reached.held_back += 1;
        }
        return None;
    };
    assert!(agent.takes_message, "sent while the run takes no message");
    assert_eq!(*refused_for, None, "retried with nothing changed");
    assert!(batch.listed().len() <= MAX_LISTED_NOTES);
    assert!(
        batch.listed().iter().all(|id| ended.contains(id)),
        "an ask of another run, or one not answered yet"
    );
    match placement {
        MessagePlacement::IntoTurn(_) => reached.into_turn += 1,
        MessagePlacement::NewTurn => reached.new_turn += 1,
    }
    if batch.more() > 0 {
        reached.counted_past_the_list += 1;
    }
    // The session is held or busy, or the agent refuses: while an ask is open,
    // whatever was reported of it, and sometimes for its own reasons.
    let ending = if agent.held {
        reached.held_when_tried += 1;
        AttemptEnding::HeldByEarlierSend
    } else if !agent.open.is_empty() {
        reached.refused_by_an_unreported_ask += 1;
        AttemptEnding::NotTaken
    } else {
        match draw_response() {
            0 => AttemptEnding::NotTaken,
            1 => AttemptEnding::RunBusy,
            _ => AttemptEnding::PerhapsTaken,
        }
    };
    *refused_for = match ending {
        AttemptEnding::PerhapsTaken => {
            for id in batch.listed() {
                assert!(told.insert(*id), "ask {id} told twice");
            }
            None
        }
        // Inside a turn only its end counts.
        AttemptEnding::RunBusy if agent.turn.is_some() => Some(AttemptEnding::NotTaken),
        AttemptEnding::RunBusy => {
            reached.busy_when_idle += 1;
            Some(AttemptEnding::RunBusy)
        }
        AttemptEnding::HeldByEarlierSend | AttemptEnding::NotTaken => Some(ending),
    };
    Some(Attempted {
        run: agent.run,
        batch,
        taken: ending == AttemptEnding::PerhapsTaken,
        ending,
    })
}
