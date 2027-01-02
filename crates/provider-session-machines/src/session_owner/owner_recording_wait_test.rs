//! Prompts of one line while the session log falls behind and catches up, against a stand-in for
//! the store, the log and the agent. The store takes marks and undos in order, and each can fail
//! or stay without an answer.
use super::*;
use hegel::generators::{self as gs, Generator as _};
use reach_test_support::ReachTracker;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;

const BEHIND: RecordingWait = RecordingWait {
    hold: PromptRecordingHold::SaveStalled,
    since_ms: Some(7),
    behind_for: None,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    Applied,
    Failed,
    /// Nobody hears whether it was written.
    Unknown {
        written: bool,
    },
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Prompt,
    /// The delivery that a caller gets when it names none.
    AutoPrompt,
    /// A caller that wants to be refused when it cannot start at once.
    DirectPrompt,
    LogBehind,
    LogCaughtUp,
    StoreAnswers(Answer),
    /// The undo's time is over.
    UndoDeadline,
    TurnEnds,
    /// The running turn is asked to stop; it goes on until it ends.
    CancelTurn,
    /// Of the prompts that have not ended, counted from the first.
    Cancel(usize),
    Close,
}

#[derive(Clone, Debug)]
enum Write {
    Mark(OwnerInput),
    Undo(OwnerInput),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Finished,
    NotSent(RevokeReason),
}

struct Line {
    owner: SessionOwnerState,
    generation: SessionGeneration,
    behind: bool,
    closed: bool,
    lane: VecDeque<Write>,
    /// What a restart would read: the prompt may have been sent.
    marked: BTreeSet<Uuid>,
    parked: Option<(OwnerInput, Uuid)>,
    undo_armed: Vec<OwnerInput>,
    /// Callers that know where their prompt is: it waits, it was sent, or it ended.
    answered: BTreeSet<Uuid>,
    running: Option<DispatchAuthorization>,
    submitted: Vec<OwnerInput>,
    sent: Vec<Uuid>,
    put_back: BTreeSet<Uuid>,
    ended: BTreeMap<Uuid, End>,
    numbers: u64,
}

impl Line {
    fn new() -> Self {
        let mut owner = fresh();
        let run = restore_live(&mut owner, 1);
        Self {
            owner,
            generation: run.generation,
            behind: false,
            closed: false,
            lane: VecDeque::new(),
            marked: BTreeSet::new(),
            parked: None,
            undo_armed: Vec::new(),
            answered: BTreeSet::new(),
            running: None,
            submitted: Vec::new(),
            sent: Vec::new(),
            put_back: BTreeSet::new(),
            ended: BTreeMap::new(),
            numbers: 100,
        }
    }

    fn number(&mut self) -> u64 {
        self.numbers += 1;
        self.numbers
    }

    /// A late event changes nothing, as in the owner's task.
    fn deliver(&mut self, event: OwnerEvent) {
        let mut events = VecDeque::from([event]);
        while let Some(event) = events.pop_front() {
            let Ok(decision) = decide(&self.owner, event) else {
                continue;
            };
            self.owner = decision.next;
            for effect in decision.effects.effects {
                events.extend(self.execute(effect));
            }
            // As the owner's task does after each step: an alarm that nothing waits for is dropped.
            let owner = &self.owner;
            self.undo_armed.retain(|input| {
                let input = input.clone();
                owner.has_pending_deadline(&OwnerDeadline::UndoStore { input })
            });
        }
    }

    /// What the executor, the agent and the caller do with one effect.
    fn execute(&mut self, effect: OwnerEffect) -> Option<OwnerEvent> {
        match effect {
            OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(input)) if self.behind => {
                let attempt = uuid(self.number());
                self.parked = Some((input.clone(), attempt));
                Some(OwnerEvent::Store(SessionStoreResult::QueuedDispatchBusy {
                    input,
                    attempt,
                    recording: Some(BEHIND),
                }))
            }
            OwnerEffect::Store(SessionStoreRequest::MarkQueuedDispatch(input)) => {
                self.lane.push_back(Write::Mark(input));
                None
            }
            // A prompt that starts at once is marked whatever the log does.
            OwnerEffect::Store(SessionStoreRequest::MarkDispatch(mark)) => {
                self.lane.push_back(Write::Mark(mark.input));
                None
            }
            OwnerEffect::Store(SessionStoreRequest::UndoDispatch(input)) => {
                self.lane.push_back(Write::Undo(input));
                None
            }
            OwnerEffect::Store(SessionStoreRequest::RecordTerminal { write, .. }) => {
                Some(OwnerEvent::Store(SessionStoreResult::Terminal {
                    write,
                    outcome: EffectOutcome::Applied,
                }))
            }
            OwnerEffect::Arm {
                deadline: OwnerDeadline::UndoStore { input },
                ..
            } => {
                self.undo_armed.push(input);
                None
            }
            OwnerEffect::Authorize {
                authorization,
                work: AuthorizedWork::Prompt(input),
            } => Some(self.offer(authorization, &input)),
            OwnerEffect::DrainCancel(authorization) => Some(OwnerEvent::Dispatch(
                DispatchResult::CancelDrainFinished(authorization),
            )),
            OwnerEffect::TakeCancel { authorization, .. } => {
                Some(OwnerEvent::Dispatch(DispatchResult::CancelTaken {
                    authorization,
                    drain: CancelDrainReport::Drained,
                }))
            }
            OwnerEffect::Wire(SessionWireRequest::Close(run)) => {
                Some(close_reply(run, WireOutcome::Confirmed(())))
            }
            OwnerEffect::Reply(reply) => {
                self.caller_hears(reply);
                None
            }
            OwnerEffect::InputQueued(input) => {
                assert!(
                    self.answered.insert(input.operation),
                    "told twice that it waits"
                );
                None
            }
            _ => None,
        }
    }

    fn offer(&mut self, authorization: DispatchAuthorization, input: &OwnerInput) -> OwnerEvent {
        assert!(self.marked.contains(&input.operation), "offered unmarked");
        if self.behind {
            self.put_back.insert(input.operation);
            return OwnerEvent::PromptRecordingBlocked {
                authorization,
                reason: BEHIND,
            };
        }
        assert!(!self.sent.contains(&input.operation), "sent twice");
        assert!(self.running.is_none(), "two turns at once");
        self.sent.push(input.operation);
        self.answered.insert(input.operation);
        self.running = Some(authorization.clone());
        OwnerEvent::Dispatch(DispatchResult::Taken(authorization))
    }

    fn caller_hears(&mut self, reply: SessionOwnerReply) {
        let (input, end) = match reply {
            SessionOwnerReply::InputUnsent { input, reason } => (input, End::NotSent(reason)),
            SessionOwnerReply::InputFinished { input, .. }
            | SessionOwnerReply::PromptCompleted { input, .. } => (input, End::Finished),
            _ => return,
        };
        assert!(
            !matches!(end, End::NotSent(RevokeReason::RecordingBehind(_)))
                || !self.answered.contains(&input.operation),
            "a prompt of the line ended because the log is behind"
        );
        self.answered.insert(input.operation);
        let earlier = self.ended.insert(input.operation, end);
        assert_eq!(earlier, None, "a prompt ends once");
    }

    fn open_prompts(&self) -> Vec<OwnerInput> {
        let open = |input: &&OwnerInput| !self.ended.contains_key(&input.operation);
        self.submitted.iter().filter(open).cloned().collect()
    }

    fn returning(&self, operation: Uuid) -> bool {
        self.lane
            .iter()
            .any(|write| matches!(write, Write::Undo(input) if input.operation == operation))
            && self.put_back.contains(&operation)
            && self.marked.contains(&operation)
    }

    fn apply(&mut self, step: Step, reached: Option<&Mutex<BTreeSet<&'static str>>>) {
        let mark = |label| {
            if let Some(reached) = reached {
                reached.lock().unwrap().insert(label);
            }
        };
        match step {
            Step::Prompt | Step::AutoPrompt | Step::DirectPrompt => {
                if self.closed {
                    return;
                }
                let admission = if matches!(step, Step::AutoPrompt) {
                    if matches!(self.owner.snapshot().turn, SessionTurn::Cancelling { .. }) {
                        mark("auto while a turn is cancelled");
                    }
                    if self.parked.is_some() {
                        mark("auto behind a parked prompt");
                    }
                    if self
                        .open_prompts()
                        .iter()
                        .any(|ahead| self.returning(ahead.operation))
                    {
                        mark("auto behind one on its way back");
                    }
                    PromptAdmission::Auto {
                        steering_supported: false,
                    }
                } else if matches!(step, Step::DirectPrompt) {
                    PromptAdmission::Direct
                } else {
                    PromptAdmission::Queue
                };
                let number = self.number();
                let input = input(self.generation, number);
                let prompt = OwnerEvent::Command(SessionOwnerCommand::Prompt {
                    input: input.clone(),
                    admission,
                });
                // Refused at once, as `auto` is while a turn runs that takes no steer, and
                // `direct` behind anything: the caller has its answer.
                if decide(&self.owner, prompt.clone()).is_err() {
                    if matches!(step, Step::DirectPrompt) && self.parked.is_some() {
                        mark("direct refused behind a parked prompt");
                    }
                    return;
                }
                if matches!(step, Step::DirectPrompt) {
                    // A cancelled prompt has left the line before its caller hears of it.
                    let line = self.owner.snapshot().queue;
                    assert!(line.is_empty(), "direct took a place behind {line:?}");
                }
                self.submitted.push(input);
                self.deliver(prompt);
            }
            Step::LogBehind => {
                self.behind = true;
                if matches!(self.lane.front(), Some(Write::Mark(_))) {
                    mark("behind between the mark and the send");
                }
            }
            Step::LogCaughtUp => {
                self.behind = false;
                if let Some((input, attempt)) = self.parked.take() {
                    mark("parked before the mark");
                    self.deliver(OwnerEvent::Store(SessionStoreResult::QueuedDispatchReady {
                        input,
                        attempt,
                    }));
                }
            }
            Step::StoreAnswers(answer) => self.store_answers(answer, &mark),
            Step::UndoDeadline => {
                if let Some(input) = self.undo_armed.pop() {
                    self.deliver(OwnerEvent::Deadline(OwnerDeadline::UndoStore { input }));
                }
            }
            Step::TurnEnds => {
                if let Some(authorization) = self.running.take() {
                    self.deliver(OwnerEvent::Dispatch(DispatchResult::PromptFinished {
                        authorization,
                        outcome: WireOutcome::Confirmed(PromptCompletion {
                            turn_usage: None,
                            stop_reason: session_event_model::StopReason::EndTurn,
                            local_cause: None,
                            response: String::new(),
                        }),
                    }));
                }
            }
            Step::CancelTurn => {
                if let SessionTurn::Running { turn } = self.owner.snapshot().turn {
                    self.deliver(OwnerEvent::Command(SessionOwnerCommand::CancelTurn {
                        generation: self.generation,
                        turn,
                    }));
                }
            }
            Step::Cancel(place) => {
                let Some(input) = self.open_prompts().get(place).cloned() else {
                    return;
                };
                if self.sent.contains(&input.operation) {
                    return;
                }
                if self.returning(input.operation) {
                    mark("cancelled on its way back");
                } else if self
                    .parked
                    .as_ref()
                    .is_some_and(|(waits, _)| *waits == input)
                {
                    mark("cancelled while it waits");
                }
                self.deliver(OwnerEvent::Command(SessionOwnerCommand::CancelQueued {
                    generation: self.generation,
                    input: input.input,
                }));
            }
            Step::Close => {
                if self.closed || self.running.is_some() {
                    return;
                }
                if self
                    .open_prompts()
                    .iter()
                    .any(|input| self.returning(input.operation))
                {
                    mark("closed with one on its way back");
                }
                self.closed = true;
                let attempt = CloseAttempt(uuid(self.number()));
                self.deliver(OwnerEvent::Command(SessionOwnerCommand::Close {
                    generation: self.generation,
                    attempt,
                }));
            }
        }
        self.nobody_waits_without_an_answer();
        for operation in &self.sent {
            if self.put_back.contains(operation) {
                mark("sent after it was put back");
            } else {
                mark("sent");
            }
        }
    }

    /// While the line stands still, everyone in it knows. Only the head can be without an answer,
    /// and only for as long as the store writes its mark.
    fn nobody_waits_without_an_answer(&self) {
        for input in self.open_prompts() {
            let in_the_store = self.lane.iter().any(
                |write| matches!(write, Write::Mark(marks) | Write::Undo(marks) if *marks == input),
            );
            assert!(
                self.answered.contains(&input.operation) || in_the_store,
                "nobody told the caller of {input:?}"
            );
        }
    }

    fn store_answers(&mut self, answer: Answer, mark: &impl Fn(&'static str)) {
        let outcome = match answer {
            Answer::Applied => EffectOutcome::Applied,
            Answer::Failed => EffectOutcome::Failed,
            Answer::Unknown { .. } => EffectOutcome::Unknown,
        };
        let written = matches!(answer, Answer::Applied | Answer::Unknown { written: true });
        let result = match self.lane.pop_front() {
            None => return,
            Some(Write::Mark(input)) => {
                if written {
                    self.marked.insert(input.operation);
                }
                SessionStoreResult::Dispatch { input, outcome }
            }
            Some(Write::Undo(input)) => {
                if self.returning_input(&input) {
                    match answer {
                        Answer::Applied => {}
                        Answer::Failed => mark("undo failed"),
                        Answer::Unknown { .. } => mark("undo without an answer"),
                    }
                }
                if written {
                    self.marked.remove(&input.operation);
                }
                SessionStoreResult::UndoDispatch { input, outcome }
            }
        };
        self.deliver(OwnerEvent::Store(result));
    }

    fn returning_input(&self, input: &OwnerInput) -> bool {
        self.put_back.contains(&input.operation) && !self.ended.contains_key(&input.operation)
    }

    /// The log is current, the store answers and every turn ends: nothing may be left over.
    fn let_everything_end(&mut self) {
        for _ in 0..1_000 {
            if self.open_prompts().is_empty() {
                return;
            }
            for step in [
                Step::LogCaughtUp,
                Step::StoreAnswers(Answer::Applied),
                Step::UndoDeadline,
                Step::TurnEnds,
            ] {
                self.apply(step, None);
            }
        }
        panic!("prompts never end: {:?}", self.owner.snapshot().queue);
    }
}

/// Over any order: nothing is sent while the log is behind, nothing twice, everything in its
/// order; every prompt ends once, and none because of the log.
#[test]
fn a_line_keeps_its_prompts_while_the_log_is_behind() {
    let reach = Mutex::new(ReachTracker::new(&[
        "sent",
        "sent after it was put back",
        "auto behind a parked prompt",
        "auto behind one on its way back",
        "direct refused behind a parked prompt",
        "auto while a turn is cancelled",
        "parked before the mark",
        "behind between the mark and the send",
        "undo failed",
        "undo without an answer",
        "cancelled while it waits",
        "cancelled on its way back",
        "closed with one on its way back",
    ]));
    hegel::Hegel::new(|case| {
        // Most writes work, or few histories would get past a mark.
        let answer = || {
            gs::integers::<u8>().max_value(9).map(|drawn| match drawn {
                0 | 1 => Answer::Failed,
                2 => Answer::Unknown { written: true },
                3 => Answer::Unknown { written: false },
                _ => Answer::Applied,
            })
        };
        let step = hegel::one_of!(
            gs::just(Step::Prompt),
            gs::just(Step::Prompt),
            gs::just(Step::AutoPrompt),
            gs::just(Step::AutoPrompt),
            gs::just(Step::DirectPrompt),
            gs::just(Step::LogBehind),
            gs::just(Step::LogBehind),
            gs::just(Step::LogCaughtUp),
            gs::just(Step::LogCaughtUp),
            // A prompt that was put back is sent after four answers of the store, in this order.
            answer().map(Step::StoreAnswers),
            answer().map(Step::StoreAnswers),
            answer().map(Step::StoreAnswers),
            answer().map(Step::StoreAnswers),
            answer().map(Step::StoreAnswers),
            answer().map(Step::StoreAnswers),
            gs::just(Step::UndoDeadline),
            gs::just(Step::TurnEnds),
            gs::just(Step::TurnEnds),
            gs::just(Step::CancelTurn),
            // The first prompt is the one that can be on its way back.
            gs::just(Step::Cancel(0)),
            gs::just(Step::Cancel(0)),
            gs::integers::<usize>().max_value(2).map(Step::Cancel),
        );
        // Long enough that a prompt can be put back, wait and be sent, and trouble can follow.
        let mut steps = case.draw(gs::vecs(step).min_size(30).max_size(60));
        // A close ends the line for good, so it comes at most once, and in about half of them.
        let close = case.draw(gs::integers::<usize>().max_value(90));
        if close < steps.len() {
            steps.insert(close, Step::Close);
        }
        let mut line = Line::new();
        let reached = Mutex::default();
        for step in steps {
            line.apply(step, Some(&reached));
        }
        // Counted once for each history, and before the phase that lets everything end.
        for label in reached.into_inner().unwrap() {
            reach.lock().unwrap().mark(label);
        }
        line.let_everything_end();
        let place = |operation: &Uuid| {
            line.submitted
                .iter()
                .position(|input| input.operation == *operation)
        };
        assert!(
            line.sent.is_sorted_by_key(place),
            "sent in their order: {:?}",
            line.sent
        );
    })
    .settings(hegel::Settings::new().test_cases(3_000).database(None))
    .run();
    let reach = reach.lock().unwrap();
    println!("{reach:#?}");
    reach.assert_all_reached();
}

/// The exact moment: the mark is written, and then the log falls behind.
#[test]
fn a_prompt_that_was_marked_goes_back_to_its_place_and_says_why_it_waits() {
    let mut line = Line::new();
    line.apply(Step::Prompt, None);
    line.apply(Step::Prompt, None);
    let first_two = line.submitted.clone();
    line.apply(Step::LogBehind, None);
    line.apply(Step::StoreAnswers(Answer::Applied), None);

    let queue = line.owner.snapshot().queue;
    let places: Vec<_> = queue.iter().map(|entry| entry.input.clone()).collect();
    assert_eq!(places, first_two, "both keep their places");
    assert_eq!(queue[0].recording, Some(BEHIND));
    assert!(!queue[0].started);
    assert_eq!(line.owner.snapshot().turn, SessionTurn::Idle);
    assert!(line.marked.contains(&first_two[0].operation));

    // Its undo fails, and then nobody answers: it is not offered again before it is undone.
    line.apply(Step::StoreAnswers(Answer::Failed), None);
    line.apply(Step::LogCaughtUp, None);
    assert!(line.lane.is_empty() && line.sent.is_empty());
    line.apply(Step::UndoDeadline, None);
    line.apply(Step::StoreAnswers(Answer::Unknown { written: true }), None);
    line.apply(Step::UndoDeadline, None);
    assert!(line.sent.is_empty());
    line.apply(Step::StoreAnswers(Answer::Applied), None);
    line.apply(Step::StoreAnswers(Answer::Applied), None);
    assert_eq!(line.sent, [first_two[0].operation]);
}

/// An undo that takes long is waited for, never sent beside itself: its late answer would be taken
/// for the end of a cancel that comes after the prompt was marked again.
#[test]
fn a_late_undo_is_not_sent_twice_and_does_not_answer_a_later_cancel() {
    let mut line = Line::new();
    line.apply(Step::Prompt, None);
    line.apply(Step::LogBehind, None);
    line.apply(Step::StoreAnswers(Answer::Applied), None);
    line.apply(Step::UndoDeadline, None);
    assert_eq!(line.lane.len(), 1, "one undo is on its way");

    // Late and refused: now it is sent again at once, and only now.
    line.apply(Step::StoreAnswers(Answer::Failed), None);
    assert_eq!(line.lane.len(), 1);
    line.apply(Step::StoreAnswers(Answer::Applied), None);
    line.apply(Step::LogCaughtUp, None);
    line.apply(Step::Cancel(0), None);
    line.let_everything_end();

    let operation = line.submitted[0].operation;
    assert_eq!(
        line.ended.get(&operation),
        Some(&End::NotSent(RevokeReason::QueueCancelled))
    );
    assert_eq!(line.sent, Vec::<Uuid>::new());
}

/// D41: a session that is idle takes no new prompt while the log is behind.
#[test]
fn a_new_prompt_to_an_idle_session_is_refused_with_the_reason() {
    let mut state = fresh();
    let run = restore_live(&mut state, 1);
    let input = input(run.generation, 2);
    enqueue_prompt(&mut state, &input);
    let offered = apply(&mut state, mark_prompt(&input));

    let refused = apply(
        &mut state,
        OwnerEvent::PromptRecordingBlocked {
            authorization: authorization(&offered),
            reason: BEHIND,
        },
    );
    let undone = apply(
        &mut state,
        OwnerEvent::Store(SessionStoreResult::UndoDispatch {
            input: input.clone(),
            outcome: EffectOutcome::Applied,
        }),
    );

    assert!(
        refused.contains(&OwnerEffect::Store(SessionStoreRequest::UndoDispatch(
            input.clone()
        )))
    );
    let reason = RevokeReason::RecordingBehind(BEHIND);
    assert!(
        undone.contains(&OwnerEffect::Reply(SessionOwnerReply::InputUnsent {
            input,
            reason
        }))
    );
    assert!(
        reason
            .display_detail()
            .contains("Send the prompt again when saving has caught up")
    );
}

/// The delivery that a caller gets when it names none. Whether it waits follows from the line.
#[test]
fn a_prompt_behind_a_waiting_one_takes_its_place_and_its_caller_hears_why() {
    for on_its_way_back in [false, true] {
        let mut line = Line::new();
        if on_its_way_back {
            line.apply(Step::Prompt, None);
            line.apply(Step::LogBehind, None);
            line.apply(Step::StoreAnswers(Answer::Applied), None);
            assert!(line.returning(line.submitted[0].operation));
        } else {
            line.apply(Step::LogBehind, None);
            line.apply(Step::Prompt, None);
            assert!(line.parked.is_some());
        }
        let ahead = line.submitted[0].clone();
        let behind = input(line.generation, 50);
        let direct = OwnerEvent::Command(SessionOwnerCommand::Prompt {
            input: input(line.generation, 51),
            admission: PromptAdmission::Direct,
        });
        let busy = if on_its_way_back {
            EffectInProgress::PromptDispatch
        } else {
            EffectInProgress::QueuedPrompts
        };
        assert!(matches!(
            decide(&line.owner, direct),
            Err(SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(blocker)))
                if blocker == busy
        ));

        let effects = command(
            &mut line.owner,
            SessionOwnerCommand::Prompt {
                input: behind.clone(),
                admission: PromptAdmission::Auto {
                    steering_supported: false,
                },
            },
        );

        assert!(effects.contains(&OwnerEffect::InputQueued(behind.clone())));
        let snapshot = line.owner.snapshot();
        let places: Vec<_> = snapshot
            .queue
            .iter()
            .map(|entry| entry.input.clone())
            .collect();
        assert_eq!(places, [ahead.clone(), behind.clone()]);
        assert_eq!(snapshot.recording_wait_of(behind.operation), Some(BEHIND));

        line.submitted.push(behind.clone());
        line.answered.insert(behind.operation);
        line.let_everything_end();
        assert_eq!(line.sent, [ahead.operation, behind.operation]);
    }
}

/// D41 stays: with nothing before it, the same prompt would start at once, so it is refused.
#[test]
fn an_auto_prompt_with_an_empty_line_is_still_refused_while_the_log_is_behind() {
    let mut line = Line::new();
    line.apply(Step::LogBehind, None);
    line.apply(Step::AutoPrompt, None);
    line.lane
        .iter()
        .for_each(|write| assert!(matches!(write, Write::Mark(_))));
    line.apply(Step::StoreAnswers(Answer::Applied), None);
    line.apply(Step::StoreAnswers(Answer::Applied), None);

    let operation = line.submitted[0].operation;
    assert_eq!(
        line.ended.get(&operation),
        Some(&End::NotSent(RevokeReason::RecordingBehind(BEHIND)))
    );
    assert_eq!(line.sent, Vec::<Uuid>::new());
}
