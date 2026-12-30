//! A saved state survives a new command owner. The model does not call the production gate.
use crate::queue_hold_steps::{Edit, HOLDS, HeldPrompt, Hold, HoldStep, idle_progress};
use crate::r67_r66_bodies_and_bytes::QueueFault;
use crate::support::{
    authority_feed::{snapshot, sync},
    command_rig::{Rig, TestSession, auto, driver, interrupt, person, queue, workspace},
    made_up_agent::AgentCall,
};
use std::hash::{BuildHasher, RandomState};
use std::{
    collections::BTreeMap,
    sync::{Mutex, atomic::Ordering},
};
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_calls::{
    CommandAction as Action, CommandEnding as Ending, CommandResponse, ReadContractVersion,
};
use switchboard_session_command_service::{
    CommandAgentPort, ControlOutcome, ForkOutcome, SessionControl,
};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode as Code;
use switchboard_session_ports::test_support::fixture_feed_epoch;
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum State {
    Open,
    Closed,
    Archived,
}

async fn issue(
    rig: &Rig,
    session: &TestSession,
    action: Action,
    version: ReadContractVersion,
) -> Ending {
    let mut request = rig.command(session, &rig.new_request_id(), action);
    request.read_version = version;
    rig.ending(&driver(person(1), &workspace(1)), request).await
}

async fn fork_once(rig: &Rig, session: &TestSession, version: ReadContractVersion) {
    let caller = driver(person(1), &workspace(1));
    let before = rig.agent.running();
    let waits = rig.waiting(session).await;
    let calls = rig.agent.call_count();
    let forks = rig.agent.forks();
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: format!("copy-{forks}").parse().expect("child"),
    });
    let mut request = rig.command(
        session,
        &rig.new_request_id(),
        Action::ForkSession { cut_item_id: None },
    );
    request.read_version = version;
    let answer = rig.ending(&caller, request.clone()).await;
    assert!(matches!(answer, Ending::Forked { .. }), "{answer:?}");
    assert_eq!(rig.ending(&caller, request).await, answer);
    assert_eq!(rig.agent.forks(), forks + 1);
    assert_eq!(rig.agent.call_count(), calls + 1);
    assert_eq!(rig.agent.running(), before);
    assert_eq!(rig.waiting(session).await, waits);
    let child = rig.central.registrations().pop().expect("registered");
    assert_eq!(
        rig.writer
            .waiting_prompts(&child.child)
            .await
            .expect("queue")
            .entry_count(),
        0
    );
}

#[tokio::test]
async fn saved_controls_and_fork_across_read_versions() {
    for version in [ReadContractVersion::V1, ReadContractVersion::V2] {
        let rig = Rig::open().await;
        let session = rig.add_session("parent", Some(&workspace(1))).await;
        let caller = driver(person(1), &workspace(1));
        if version == ReadContractVersion::V1 {
            for action in [
                Action::CompactSession,
                Action::CloseSession,
                Action::ReopenSession,
                Action::ArchiveSession,
            ] {
                let mut request = rig.command(&session, &rig.new_request_id(), action);
                request.read_version = version;
                let before = rig.newest(&session).await;
                assert_eq!(rig.submit(&caller, request).await, CommandResponse::Refused);
                assert_eq!(rig.newest(&session).await, before);
            }
        }
        rig.agent.enable_compact();
        fork_once(&rig, &session, version).await;
        assert!(matches!(
            issue(
                &rig,
                &session,
                Action::CompactSession,
                ReadContractVersion::V2
            )
            .await,
            Ending::CompactionStarted { .. }
        ));
        let queued = rig.command(&session, &rig.new_request_id(), queue("original"));
        assert!(matches!(
            rig.ending(&caller, queued.clone()).await,
            Ending::Queued { .. }
        ));
        assert!(matches!(
            issue(
                &rig,
                &session,
                Action::CloseSession,
                ReadContractVersion::V2
            )
            .await,
            Ending::Closed { .. }
        ));
        for (reason, state) in [
            (Code::SessionClosed, State::Closed),
            (Code::SessionArchived, State::Archived),
        ] {
            fork_once(&rig, &session, version).await;
            assert!(matches!(
                issue(&rig, &session, Action::CompactSession, ReadContractVersion::V2).await,
                Ending::Refused { reason: actual, .. } if actual == reason
            ));
            for action in [auto("blocked"), Action::ResumeQueue] {
                let reason = if version == ReadContractVersion::V1 {
                    Code::HistoryNotRestored
                } else {
                    reason
                };
                assert!(
                    matches!(issue(&rig,&session,action,version).await, Ending::Refused{reason:actual,..} if actual==reason)
                );
            }
            if state == State::Closed {
                let mut request =
                    rig.command(&session, &rig.new_request_id(), Action::ReopenSession);
                request.read_version = ReadContractVersion::V1;
                assert_eq!(
                    rig.submit(&caller, request.clone()).await,
                    CommandResponse::Refused
                );
                request.read_version = ReadContractVersion::V2;
                let calls = rig.agent.calls();
                let reply = rig.ending(&caller, request.clone()).await;
                assert!(matches!(reply, Ending::Reopened { .. }));
                assert_eq!(rig.ending(&caller, request).await, reply);
                rig.service.dispatch_waiting(&session.key).await;
                assert_eq!(rig.agent.calls(), calls);
                assert_eq!(rig.agent.prompt_calls_for(&queued.request_id), 0);
                assert!(
                    matches!(rig.waiting(&session).await.as_slice(), [entry] if entry.state==WaitingState::Paused)
                );
                assert!(matches!(
                    issue(&rig, &session, auto("next"), version).await,
                    Ending::Started { .. }
                ));
                assert!(rig.agent.calls().contains(&AgentCall::Restore));
                assert!(matches!(
                    issue(
                        &rig,
                        &session,
                        Action::ArchiveSession,
                        ReadContractVersion::V2
                    )
                    .await,
                    Ending::Archived { .. }
                ));
                assert!(rig.waiting(&session).await.is_empty());
            }
        }
        for action in [Action::ReopenSession, Action::CloseSession] {
            assert!(matches!(
                issue(&rig, &session, action, ReadContractVersion::V2).await,
                Ending::Refused {
                    reason: Code::SessionArchived,
                    ..
                }
            ));
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Operation {
    Close,
    Reopen,
    Archive,
    Compact,
    Fork,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Fault(QueueFault),
    Hold(HoldStep),
    Edit(Edit),
    Prompt,
    Queue,
    Close,
    Reopen,
    Archive,
    Fork,
    Compact,
    Stop,
    Resume,
    SendNow,
    OtherDoor,
    Lost(Operation, bool),
    Reconnect,
    Restart,
}

#[derive(Default)]
struct Coverage {
    states: BTreeMap<State, usize>,
    steps: BTreeMap<Step, usize>,
}

fn steps() -> Vec<Step> {
    let mut all = vec![
        Step::Prompt,
        Step::Queue,
        Step::Close,
        Step::Reopen,
        Step::Archive,
        Step::Fork,
        Step::Compact,
        Step::Stop,
        Step::Resume,
        Step::SendNow,
        Step::OtherDoor,
        Step::Reconnect,
        Step::Restart,
    ];
    for operation in [
        Operation::Close,
        Operation::Reopen,
        Operation::Archive,
        Operation::Compact,
        Operation::Fork,
    ] {
        all.extend([Step::Lost(operation, false), Step::Lost(operation, true)]);
    }
    all
}

async fn lost(rig: &Rig, session: &TestSession, state: &mut State, op: Operation, applied: bool) {
    let daily = &rig.agent.daily;
    let children = daily.detached_children.lock().expect("children").len();
    let action = match op {
        Operation::Close => Action::CloseSession,
        Operation::Reopen => Action::ReopenSession,
        Operation::Archive => Action::ArchiveSession,
        Operation::Compact => Action::CompactSession,
        Operation::Fork => {
            rig.agent.script_fork(ForkOutcome::Forked {
                child_session_id: format!("lost-{}", rig.agent.forks())
                    .parse()
                    .expect("child"),
            });
            Action::ForkSession { cut_item_id: None }
        }
    };
    let script = if op == Operation::Archive {
        &rig.central.lost_end
    } else {
        &daily.lose_reply
    };
    *script.lock().expect("script") = Some(applied);
    let sender = driver(person(1), &workspace(1));
    let request = rig.command(session, &rig.new_request_id(), action);
    let attempts = || {
        (
            rig.agent.forks(),
            daily.controls.load(Ordering::SeqCst),
            daily.compact.load(Ordering::SeqCst),
            rig.central.ends.load(Ordering::SeqCst),
        )
    };
    let first = rig.ending(&sender, request.clone()).await;
    assert!(
        matches!(first, Ending::MayHaveHappened { .. }),
        "{op:?} {first:?}"
    );
    assert!(script.lock().expect("script consumed").is_none());
    let once = attempts();
    let repeated = rig.ending(&sender, request).await;
    if applied && op == Operation::Archive {
        assert!(matches!(repeated, Ending::Archived { .. }), "{repeated:?}");
    } else {
        assert_eq!(repeated, first);
    }
    assert_eq!(attempts(), once, "repeated {op:?}");
    match op {
        Operation::Close if applied => *state = State::Closed,
        Operation::Reopen if applied => *state = State::Open,
        Operation::Archive if applied => *state = State::Archived,
        Operation::Compact => assert_eq!(rig.agent.running().is_some(), applied),
        Operation::Fork => assert_eq!(
            daily.detached_children.lock().expect("children").len(),
            children + usize::from(applied)
        ),
        _ => {}
    }
}

async fn history(
    count: usize,
    mut draw: impl FnMut(State, bool, bool) -> Step,
    coverage: &Mutex<Coverage>,
) {
    let mut rig = Rig::open().await;
    let session = rig.add_session("history", Some(&workspace(1))).await;
    let sender = driver(person(1), &workspace(1));
    let mut state = State::Open;
    let mut accepted = Vec::<RequestId>::new();
    let mut holds = Vec::<HeldPrompt>::new();
    let version = ReadContractVersion::V2;
    rig.agent.enable_compact();
    let mut prior = rig.waiting(&session).await;
    for _ in 0..count {
        let step = draw(state, rig.agent.running().is_some(), !prior.is_empty());
        let before = rig.agent.call_count();
        match step {
            Step::Fault(fault) => {
                assert!(prior.is_empty());
                accepted.extend(Box::pin(fault.exercise(&rig, &session)).await);
            }
            Step::Hold(hold) => {
                if state != State::Open
                    || (hold.kind == Hold::Withdrawn
                        && holds.iter().any(|h| h.kind == Hold::Withdrawn))
                {
                    continue;
                }
                let held = Box::pin(hold.exercise(&rig, &session)).await;
                accepted.push(held.neighbour.clone());
                holds.push(held);
            }
            Step::Edit(edit) => {
                let Some(held) = holds
                    .iter_mut()
                    .find(|h| !h.removed && (edit != Edit::Send || h.kind == Hold::Uncertain))
                else {
                    continue;
                };
                Box::pin(held.edit(&rig, &session, edit)).await;
            }
            Step::Lost(op, applied) => {
                let eligible = match op {
                    Operation::Fork => true,
                    Operation::Close => state == State::Open,
                    Operation::Reopen => state == State::Closed,
                    Operation::Archive => state != State::Archived,
                    Operation::Compact => state == State::Open && rig.agent.running().is_none(),
                };
                if !eligible {
                    continue;
                }
                lost(&rig, &session, &mut state, op, applied).await;
            }
            Step::OtherDoor => {
                if state != State::Open {
                    continue;
                }
                let waiting = rig.waiting(&session).await;
                for control in [SessionControl::Close, SessionControl::Reopen] {
                    assert_eq!(
                        rig.agent.save_control(&session.key, control).await,
                        ControlOutcome::Saved
                    );
                }
                rig.agent.set_loaded(true);
                rig.service.dispatch_waiting(&session.key).await;
                let after = rig.waiting(&session).await;
                assert_eq!(after.len(), waiting.len());
                assert!(
                    after
                        .iter()
                        .all(|entry| entry.state == WaitingState::Paused)
                );
                assert_eq!(rig.agent.call_count(), before);
            }
            Step::Resume | Step::SendNow => {
                let action = if step == Step::Resume {
                    Action::ResumeQueue
                } else {
                    let Some(entry) = prior
                        .iter()
                        .find(|e| !holds.iter().any(|h| h.id == e.request_id))
                        .cloned()
                    else {
                        continue;
                    };
                    Action::SendQueuedNow {
                        target_request_id: entry.request_id,
                        expected_version: crate::support::command_rig::version(entry.version),
                    }
                };
                let answer = issue(&rig, &session, action, version).await;
                match state {
                    State::Open => {
                        assert!(matches!(answer, Ending::QueueChanged { .. }), "{answer:?}")
                    }
                    State::Closed => assert!(matches!(
                        answer,
                        Ending::Refused {
                            reason: Code::SessionClosed,
                            ..
                        }
                    )),
                    State::Archived => assert!(matches!(
                        answer,
                        Ending::Refused {
                            reason: Code::SessionArchived,
                            ..
                        }
                    )),
                }
            }
            Step::Fork => fork_once(&rig, &session, version).await,
            Step::Restart => rig = Box::pin(rig.restart()).await,
            Step::Reconnect => {
                rig.feed.link_lost();
                sync(&rig.feed, snapshot(fixture_feed_epoch()));
                rig.service.dispatch_waiting(&session.key).await;
            }
            Step::Stop => {
                if let Some(turn) = rig.agent.running() {
                    assert_eq!(state, State::Open);
                    assert!(matches!(
                        issue(&rig, &session, interrupt(&turn), version).await,
                        Ending::StopRequested { .. }
                    ));
                    rig.end_turn(&session).await;
                } else {
                    continue;
                }
            }
            _ => {
                let action = match step {
                    Step::Prompt => auto("direct"),
                    Step::Queue => queue("kept"),
                    Step::Compact => Action::CompactSession,
                    Step::Archive => Action::ArchiveSession,
                    Step::Close => Action::CloseSession,
                    Step::Reopen => Action::ReopenSession,
                    _ => panic!("unexpected lifecycle command {step:?}"),
                };
                let request = rig.command(&session, &rig.new_request_id(), action);
                let answer = rig.ending(&sender, request.clone()).await;
                if state == State::Archived && !matches!(step, Step::Archive) {
                    assert!(
                        matches!(
                            answer,
                            Ending::Refused {
                                reason: Code::SessionArchived,
                                ..
                            }
                        ),
                        "{answer:?}"
                    );
                } else if state == State::Closed
                    && matches!(step, Step::Prompt | Step::Queue | Step::Compact)
                {
                    assert!(matches!(
                        answer,
                        Ending::Refused {
                            reason: Code::SessionClosed,
                            ..
                        }
                    ));
                } else {
                    match step {
                        Step::Close => {
                            assert!(matches!(answer, Ending::Closed { .. }));
                            state = State::Closed;
                        }
                        Step::Reopen => {
                            assert!(matches!(answer, Ending::Reopened { .. }));
                            state = State::Open;
                        }
                        Step::Archive if state != State::Archived => {
                            assert!(matches!(answer, Ending::Archived { .. }));
                            state = State::Archived;
                        }
                        Step::Queue => {
                            assert!(matches!(
                                answer,
                                Ending::Queued { .. } | Ending::Started { .. }
                            ));
                            accepted.push(request.request_id);
                        }
                        Step::Prompt => assert!(
                            matches!(answer, Ending::Started { .. } | Ending::Steered { .. }),
                            "{answer:?}"
                        ),
                        Step::Compact => assert!(matches!(
                            answer,
                            Ending::CompactionStarted { .. }
                                | Ending::Refused {
                                    reason: Code::TurnRunning,
                                    ..
                                }
                        )),
                        Step::Archive => assert!(matches!(
                            answer,
                            Ending::Refused {
                                reason: Code::SessionEnded,
                                ..
                            }
                        )),
                        _ => panic!("unexpected lifecycle command {step:?}"),
                    }
                }
            }
        }
        {
            let mut hits = coverage.lock().expect("coverage");
            *hits.states.entry(state).or_default() += 1;
            *hits.steps.entry(step).or_default() += 1;
        }
        if state != State::Open && !matches!(step, Step::Fork | Step::Lost(Operation::Fork, _)) {
            assert_eq!(
                rig.agent.call_count(),
                before,
                "unexpected work in {state:?}"
            );
            assert!(rig.agent.running().is_none());
        }
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        for hold in &holds {
            hold.check(&rig, &session, &waiting, state == State::Archived)
                .await;
        }
        if state == State::Open {
            idle_progress(&rig, &waiting);
        }
        if !matches!(step, Step::Resume | Step::SendNow) {
            for held in prior
                .iter()
                .filter(|e| e.state == WaitingState::Paused && accepted.contains(&e.request_id))
            {
                assert_eq!(
                    rig.agent.prompt_calls_for(&held.request_id),
                    0,
                    "held neighbour started after {step:?}"
                );
            }
        }
        for id in &accepted {
            let calls = rig.agent.prompt_calls_for(id);
            let pending = waiting.iter().any(|e| e.request_id == *id);
            let ended = rig
                .writer
                .receipt(&session.key, id.as_str())
                .await
                .expect("read")
                .expect("receipt")
                .refusal
                == Some(Code::SessionArchived);
            assert_eq!(
                calls + usize::from(pending) + usize::from(ended),
                1,
                "prompt {id} after {step:?}"
            );
        }
        prior = waiting;
    }
}

#[test]
fn fixed_saved_state_histories_cover_both_lost_reply_outcomes() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let coverage = Mutex::new(Coverage::default());
    for outcome in [false, true] {
        let path = [
            Step::Prompt,
            Step::Queue,
            Step::OtherDoor,
            Step::SendNow,
            Step::Stop,
            Step::Resume,
            Step::Compact,
            Step::Stop,
            Step::Lost(Operation::Compact, outcome),
            Step::Stop,
            Step::Lost(Operation::Fork, outcome),
            Step::Fork,
            Step::Lost(Operation::Close, outcome),
            Step::Close,
            Step::Lost(Operation::Reopen, outcome),
            Step::Reopen,
            Step::Restart,
            Step::Reconnect,
            Step::Lost(Operation::Archive, outcome),
            Step::Archive,
        ];
        let mut fixed = path.into_iter();
        runtime.block_on(Box::pin(history(
            path.len(),
            |_, _, _| fixed.next().expect("fixed step"),
            &coverage,
        )));
    }
    assert_reached_all(coverage, false);
}

#[path = "saved_lifecycle_draw.rs"]
mod draw;

#[test]
fn generated_saved_state_histories_keep_prompts_and_fork_at_most_once() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let coverage = Mutex::new(Coverage::default());
    let seed = std::env::var_os("SAVED_LIFECYCLE_SEED").map_or_else(
        || RandomState::new().hash_one("saved lifecycle"),
        |value| {
            let hex = value
                .to_str()
                .expect("SAVED_LIFECYCLE_SEED must be hexadecimal");
            u64::from_str_radix(hex.strip_prefix("0x").unwrap_or(hex), 16)
                .expect("SAVED_LIFECYCLE_SEED must be a hexadecimal u64")
        },
    );
    eprintln!("saved lifecycle seed={seed:#x}");
    // Eleven groups of five and nine unrestricted histories, 64 total.
    for (index, (target, cases)) in draw::groups().enumerate() {
        let group_seed = seed ^ u64::try_from(index).expect("group");
        eprintln!("lifecycle {target:?} seed={group_seed:#x} cases={cases}");
        hegel::Hegel::new(|case| {
            let mut opening = draw::opening(&case, target).into_iter();
            let mut try_uncertain = false;
            runtime.block_on(Box::pin(history(
                24,
                |state, running, waiting| {
                    if let Some(step) = opening.next() {
                        return step;
                    }
                    if std::mem::take(&mut try_uncertain) {
                        return Step::Edit(Edit::Send);
                    }
                    let step = draw::next(&case, state, running, waiting);
                    try_uncertain = matches!(step,Step::Hold(hold) if hold.kind==Hold::Uncertain);
                    step
                },
                &coverage,
            )));
        })
        .settings(
            hegel::Settings::new()
                .test_cases(cases)
                .seed(Some(group_seed)),
        )
        .run();
    }
    assert_reached_all(coverage, true);
}

fn assert_reached_all(coverage: Mutex<Coverage>, generated: bool) {
    let hits = coverage.into_inner().expect("coverage");
    eprintln!(
        "saved lifecycle states={:?} steps={:?}",
        hits.states, hits.steps
    );
    let minimum = if generated { 5 } else { 1 };
    for state in [State::Open, State::Closed, State::Archived] {
        assert!(
            hits.states.get(&state).is_some_and(|n| *n >= minimum),
            "{state:?}"
        );
    }
    if generated {
        let mut close = 0;
        let mut stop = 0;
        let mut stop_while_behind = 0;
        let mut known = 0;
        let mut unknown = 0;
        for (step, n) in &hits.steps {
            match step {
                Step::Fault(QueueFault::CloseWhileOwed { .. }) => close += n,
                Step::Fault(QueueFault::StopWhileOwed { .. }) => stop += n,
                Step::Fault(QueueFault::StopWhileBehind { .. }) => stop_while_behind += n,
                Step::Fault(QueueFault::PartialFeed { known: true, .. }) => known += n,
                Step::Fault(QueueFault::PartialFeed { known: false, .. }) => unknown += n,
                _ => {}
            }
        }
        let send = hits
            .steps
            .get(&Step::Edit(Edit::Send))
            .copied()
            .unwrap_or_default();
        eprintln!(
            "lifecycle reached close={close} stop={stop} stop_while_behind={stop_while_behind} known={known} unknown={unknown} uncertain_send={send}"
        );
        assert!(
            stop_while_behind >= 5,
            "no outside stop during a recording delay"
        );
        assert!(
            [close, stop, known, unknown, send]
                .into_iter()
                .all(|count| count >= 5)
        );
        for kind in HOLDS {
            let count: usize = hits
                .steps
                .iter()
                .filter_map(|(step, n)| {
                    matches!(step,Step::Hold(hold) if hold.kind==kind).then_some(*n)
                })
                .sum();
            eprintln!("lifecycle hold {kind:?}={count}");
            assert!(count >= 5, "too few {kind:?}");
        }
    }
    for step in steps().into_iter().chain(
        [Step::Edit(Edit::Delete), Step::Edit(Edit::Pull)]
            .into_iter()
            .filter(|_| generated),
    ) {
        assert!(
            hits.steps.get(&step).is_some_and(|n| *n >= minimum),
            "{step:?}"
        );
    }
}
