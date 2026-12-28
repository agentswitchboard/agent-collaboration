//! Queue durability against an independent model of accepted pastes and explicit releases.
use super::super::{stage, two_kib_body};
use super::handback::TurnAtClaim;
#[path = "queue_authority_histories.rs"]
mod authority;
use super::{FAIL_CLAIM, FAIL_PAUSE, REPAIR_CLAIM, REPAIR_PAUSE, alter_log, issue, stop};
use crate::support::command_rig::{
    Rig, TestSession, driver, interrupt, person, turn, version, workspace,
};
use crate::support::made_up_agent::Placement;
use hegel::generators as gs;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_command_service::{StopOutcome, TurnEnding};
use switchboard_session_log::{AdmittedPart, BodyBlobRead, WaitingState};
use switchboard_session_payloads::{BodyBlobId, CommandReceiptState, CommandRefusalCode};
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Queue,
    EndTurn,
    TurnAtClaim,
    Stop,
    SecondStop,
    RefusedStop,
    OutsideStop,
    ResumeBeforeOutsideEnd,
    SendBeforeOutsideEnd,
    SendBeforeServiceEnd,
    LateEnd,
    HandBackBehind,
    Unload,
    Reload,
    RetryFault,
    ResumeDuringStop,
    SendDuringStop,
    FailClaim,
    FailPause,
    Repair,
    Restart,
    Resume,
    SendNow,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Waiting,
    Paused,
    Started,
    Deleted,
}

struct Paste {
    id: RequestId,
    body: String,
    blob: BodyBlobId,
    status: Status,
}

fn park(pastes: &mut [Paste]) {
    for paste in pastes {
        if paste.status == Status::Waiting {
            paste.status = Status::Paused;
        }
    }
}

fn start_next(pastes: &mut [Paste]) {
    if let Some(paste) = pastes.iter_mut().find(|p| p.status == Status::Waiting) {
        paste.status = Status::Started;
    }
}

async fn check_history(
    rig: &Rig,
    session: &TestSession,
    pastes: &[Paste],
) -> Vec<switchboard_session_log::WaitingEntry> {
    let waiting = rig.waiting(session).await;
    assert_eq!(waiting, rig.rebuilt(session).await);
    let actual: Vec<_> = waiting
        .iter()
        .map(|entry| (&entry.request_id, entry.state))
        .collect();
    let expected: Vec<_> = pastes
        .iter()
        .filter_map(|p| match p.status {
            Status::Waiting => Some((&p.id, WaitingState::Queued)),
            Status::Paused => Some((&p.id, WaitingState::Paused)),
            Status::Started | Status::Deleted => None,
        })
        .collect();
    assert_eq!(actual, expected);
    for paste in pastes {
        let receipt = rig
            .writer
            .receipt(&session.key, paste.id.as_str())
            .await
            .expect("read")
            .expect("accepted prompt on record");
        let calls = rig.agent.prompt_calls_for(&paste.id);
        assert_eq!(calls, usize::from(paste.status == Status::Started));
        match paste.status {
            Status::Waiting => assert!(matches!(
                receipt.state,
                CommandReceiptState::Queued | CommandReceiptState::Resumed
            )),
            Status::Paused => assert_eq!(receipt.state, CommandReceiptState::Paused),
            Status::Deleted => assert_eq!(receipt.state, CommandReceiptState::Cancelled),
            Status::Started => {
                assert_eq!(receipt.state, CommandReceiptState::Placed);
                assert_eq!(
                    rig.agent.prompt_for(&paste.id).expect("delivery").text,
                    paste.body
                );
            }
        }
        let blob = rig
            .writer
            .read_body_blob(&session.key, &paste.blob, 0, None)
            .await
            .expect("read paste");
        if paste.status == Status::Deleted {
            assert_eq!(blob, BodyBlobRead::Released);
        } else {
            assert!(
                matches!(blob, BodyBlobRead::Bytes { bytes, .. } if bytes == paste.body.as_bytes())
            );
        }
    }
    waiting
}

// Each targeted run varies the backlog, intervening release and the
// ordering of independent actions. Shrinks retain the same prerequisite.
fn opening(case: &hegel::TestCase, target: Option<Step>) -> Vec<Step> {
    use Step::{
        Queue, RefusedStop, Resume, ResumeDuringStop, SecondStop, SendDuringStop, SendNow, Stop,
    };
    let Some(target) = target else {
        return Vec::new();
    };
    let pair = matches!(
        target,
        Step::ResumeBeforeOutsideEnd | Step::SendBeforeOutsideEnd | Step::SendBeforeServiceEnd
    );
    let mut path = vec![Queue];
    if pair || case.draw(gs::integers::<u8>().max_value(4)) == 1 {
        path.push(Queue);
    }
    if target == Step::SendBeforeServiceEnd {
        path.insert(
            case.draw(gs::integers::<usize>().min_value(1).max_value(2)),
            Resume,
        );
    } else if target == Step::SendBeforeOutsideEnd {
        path.insert(
            case.draw(gs::integers::<usize>().min_value(1).max_value(2)),
            SendNow,
        );
    } else if case.draw(gs::booleans()) {
        path.push(case.draw(gs::sampled_from(vec![Resume, SendNow])));
    }
    match target {
        Step::Stop => {
            path.push(Stop);
            let mut repeats = [SecondStop, RefusedStop];
            let mut releases = [SendDuringStop, ResumeDuringStop];
            if case.draw(gs::booleans()) {
                repeats.reverse();
            }
            if case.draw(gs::booleans()) {
                releases.reverse();
            }
            path.extend(repeats);
            path.extend(releases);
        }
        Step::OutsideStop => path.extend([target, Step::EndTurn, Step::LateEnd, Step::Restart]),
        Step::TurnAtClaim => path.extend([target, Step::Delete]),
        Step::FailPause => path.extend([
            case.draw(gs::sampled_from(vec![Stop, Step::OutsideStop])),
            target,
        ]),
        _ => path.push(target),
    }
    path
}

async fn history(case: hegel::TestCase, target: Option<Step>, reach: &mut BTreeMap<Step, usize>) {
    let mut required = opening(&case, target).into_iter();
    let probe = Arc::new(TurnAtClaim::default());
    let mut rig = Rig::open_with_steps(probe.clone()).await;
    let shared = workspace(1);
    let session = rig.add_session("history", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let mut pastes = Vec::<Paste>::new();
    let mut stopped = false;
    let mut owed = false;
    let mut repair = None;
    let mut retries = 0;
    let mut resume = false;
    let mut releases = BTreeSet::new();
    let mut unloaded = false;
    // A stop from another client is under way, and the command owner has not heard of it.
    let mut outside = false;
    let mut last_ended = None;
    let mut waiting = rig.waiting(&session).await;
    for index in 0..case.draw(gs::integers::<u8>().min_value(9).max_value(18)) {
        let running = rig.agent.running().is_some();
        let mut choices = vec![Step::Queue, Step::Queue, Step::Restart];
        if running {
            choices.push(Step::EndTurn);
            if stopped {
                choices.extend([Step::SecondStop, Step::RefusedStop]);
            } else {
                choices.extend([Step::Stop, Step::Unload]);
                if !outside {
                    choices.push(Step::OutsideStop);
                    if waiting.len() >= 2 {
                        choices.extend([
                            Step::ResumeBeforeOutsideEnd,
                            Step::SendBeforeOutsideEnd,
                            Step::SendBeforeServiceEnd,
                        ]);
                    }
                }
            }
            if pastes.iter().any(|p| p.status == Status::Waiting) {
                if !stopped && !outside {
                    choices.extend([Step::TurnAtClaim, Step::HandBackBehind, Step::FailClaim]);
                } else if !resume && releases.is_empty() {
                    choices.push(Step::FailPause);
                }
            }
        }
        if last_ended.is_some() {
            choices.push(Step::LateEnd);
        }
        if !waiting.is_empty() {
            choices.push(Step::Delete);
            if stopped || outside {
                choices.extend([Step::ResumeDuringStop, Step::SendDuringStop]);
            } else {
                choices.extend([Step::Resume, Step::SendNow]);
            }
        }
        let step = if repair.is_some() {
            if retries > 0 {
                Step::RetryFault
            } else {
                Step::Repair
            }
        } else if unloaded {
            Step::Reload
        } else if let Some(next) = required.next() {
            assert!(choices.contains(&next), "unavailable {next:?}");
            next
        } else if pastes.is_empty() {
            Step::Queue
        } else {
            case.draw(gs::sampled_from(choices))
        };
        match step {
            Step::Queue => {
                if !running {
                    rig.agent.begin_turn(turn(&format!("outside-{index}")));
                }
                let body = two_kib_body(index);
                let (id, result) = Box::pin(stage(&rig, &sender, &session, &body)).await;
                assert!(matches!(result, CommandEnding::Queued { .. }));
                let entries = rig.waiting(&session).await;
                let entry = entries
                    .iter()
                    .find(|e| e.request_id == id)
                    .expect("accepted");
                let [AdmittedPart::ByReference { body_ref, .. }] = entry.prompt.parts.as_slice()
                else {
                    panic!("paste")
                };
                let paused = owed || pastes.iter().any(|p| p.status == Status::Paused);
                pastes.push(Paste {
                    id,
                    body,
                    blob: body_ref.blob_id.clone(),
                    status: if paused {
                        Status::Paused
                    } else {
                        Status::Waiting
                    },
                });
            }
            Step::Stop => {
                stop(&rig, &session).await;
                stopped = true;
                outside = false;
            }
            // The last word counts: it takes back every release since the first stop.
            Step::SecondStop => {
                stop(&rig, &session).await;
                resume = false;
                releases.clear();
            }
            Step::RefusedStop => {
                let target = rig.agent.running().expect("running");
                rig.agent.set_stop(StopOutcome::TurnAlreadyEnded);
                assert!(matches!(
                    issue(&rig, &session, interrupt(&target)).await,
                    CommandEnding::Refused {
                        reason: CommandRefusalCode::TurnAlreadyEnded,
                        ..
                    }
                ));
                rig.agent.set_stop(StopOutcome::Sent);
            }
            Step::SendBeforeOutsideEnd | Step::SendBeforeServiceEnd => {
                if step == Step::SendBeforeOutsideEnd {
                    rig.agent.begin_external_stop();
                } else {
                    stop(&rig, &session).await;
                }
                let ended = rig
                    .agent
                    .end_turn()
                    .expect("stop ended before notification");
                let target = case.draw(gs::sampled_from(waiting));
                let action = CommandAction::SendQueuedNow {
                    target_request_id: target.request_id.clone(),
                    expected_version: version(target.version),
                };
                assert!(matches!(
                    issue(&rig, &session, action).await,
                    CommandEnding::QueueChanged { .. }
                ));
                park(&mut pastes);
                pastes
                    .iter_mut()
                    .find(|paste| paste.id == target.request_id)
                    .expect("named paste")
                    .status = Status::Started;
                check_history(&rig, &session, &pastes).await;
                rig.service.turn_ended(&session.key, &ended).await;
            }
            Step::ResumeBeforeOutsideEnd => {
                rig.agent.begin_external_stop();
                let ended = rig.agent.end_turn().expect("outside stop");
                assert!(matches!(
                    issue(&rig, &session, CommandAction::ResumeQueue).await,
                    CommandEnding::QueueChanged { .. }
                ));
                for paste in &mut pastes {
                    if paste.status == Status::Paused {
                        paste.status = Status::Waiting;
                    }
                }
                start_next(&mut pastes);
                rig.service.turn_ended(&session.key, &ended).await;
            }
            Step::OutsideStop => {
                rig.agent.begin_external_stop();
                outside = true;
            }
            // A missed end was settled early, and now its event arrives after all.
            Step::LateEnd => {
                let turn = last_ended.take().expect("ended");
                rig.service.turn_ended(&session.key, &turn).await;
            }
            Step::HandBackBehind => {
                let twice = case.draw(gs::booleans());
                let behind = Placement::NotNow(CommandRefusalCode::RecordingBehind);
                rig.agent
                    .answer_next(std::iter::repeat_n(behind, if twice { 2 } else { 1 }));
                rig.end_turn(&session).await;
                assert!(rig.agent.answered_all());
                if twice {
                    park(&mut pastes);
                    rig.service.dispatch_waiting(&session.key).await;
                } else {
                    start_next(&mut pastes);
                }
            }
            Step::Unload => {
                rig.agent.set_loaded(false);
                rig.end_turn(&session).await;
                unloaded = true;
                outside = false;
                park(&mut pastes);
            }
            Step::Reload => {
                rig.agent.set_loaded(true);
                unloaded = false;
                rig.service.dispatch_waiting(&session.key).await;
            }
            Step::RetryFault => {
                rig.service.dispatch_waiting(&session.key).await;
                retries -= 1;
            }
            Step::FailPause | Step::FailClaim => {
                retries = case.draw(gs::integers::<u8>().min_value(1).max_value(3));
                owed = step == Step::FailPause;
                let (fail, undo) = if owed {
                    (FAIL_PAUSE, REPAIR_PAUSE)
                } else {
                    (FAIL_CLAIM, REPAIR_CLAIM)
                };
                alter_log(&rig, fail).await;
                rig.end_turn(&session).await;
                stopped = false;
                outside = false;
                repair = Some(undo);
            }
            Step::Repair => {
                alter_log(&rig, repair.take().expect("fault")).await;
                let watches = super::recording::Watches::start(&rig);
                super::recording::save_title(&rig, &session)
                    .await
                    .expect("the log can save again");
                if owed {
                    park(&mut pastes);
                    while rig
                        .waiting(&session)
                        .await
                        .iter()
                        .any(|entry| entry.state == WaitingState::Queued)
                    {
                        tokio::task::yield_now().await;
                    }
                } else {
                    start_next(&mut pastes);
                    while rig.agent.running().is_none() {
                        tokio::task::yield_now().await;
                    }
                }
                watches.close().await;
                owed = false;
            }
            Step::TurnAtClaim => {
                let mut expected = waiting;
                let first = expected
                    .iter_mut()
                    .find(|entry| entry.state == WaitingState::Queued)
                    .expect("waiting");
                first.version += 1;
                let competitor = turn(&format!("interloper-{index}"));
                probe.arm(&rig, competitor.clone());
                rig.end_turn(&session).await;
                assert_eq!(rig.agent.running(), Some(competitor));
                assert_eq!(rig.waiting(&session).await, expected);
            }
            Step::EndTurn => {
                let answer = case.draw(gs::sampled_from(vec![
                    TurnEnding::Cancelled,
                    TurnEnding::Finished,
                ]));
                if stopped || outside {
                    rig.agent
                        .remember_end(rig.agent.running().expect("running"), answer);
                }
                last_ended = Some(rig.end_turn(&session).await);
                if (stopped || (outside && answer == TurnEnding::Cancelled)) && !resume {
                    park(&mut pastes);
                    for paste in &mut pastes {
                        if paste.status == Status::Paused && releases.contains(&paste.id) {
                            paste.status = Status::Waiting;
                        }
                    }
                }
                start_next(&mut pastes);
                releases.clear();
                resume = false;
                stopped = false;
                outside = false;
            }
            Step::Restart => {
                last_ended = None;
                outside = false;
                resume = false;
                releases.clear();
                rig.agent.end_turn();
                rig = Box::pin(rig.restart()).await;
                stopped = false;
                park(&mut pastes);
                rig.service.dispatch_waiting(&session.key).await;
            }
            Step::Resume | Step::ResumeDuringStop => {
                stopped |= outside;
                outside = false;
                resume = stopped;
                assert!(matches!(
                    issue(&rig, &session, CommandAction::ResumeQueue).await,
                    CommandEnding::QueueChanged { .. }
                ));
                for paste in &mut pastes {
                    if paste.status == Status::Paused {
                        paste.status = Status::Waiting;
                    }
                }
                if !running {
                    start_next(&mut pastes);
                }
            }
            Step::SendNow | Step::SendDuringStop | Step::Delete => {
                let entry = case.draw(gs::sampled_from(waiting));
                let target_request_id = entry.request_id;
                let expected_version = version(entry.version);
                let paste = pastes
                    .iter_mut()
                    .find(|p| p.id == target_request_id)
                    .expect("in model");
                let action = if step == Step::Delete {
                    paste.status = Status::Deleted;
                    CommandAction::DeleteQueued {
                        target_request_id,
                        expected_version,
                    }
                } else {
                    stopped |= outside;
                    outside = false;
                    if stopped {
                        releases.insert(target_request_id.clone());
                    }
                    paste.status = if running {
                        Status::Waiting
                    } else {
                        Status::Started
                    };
                    CommandAction::SendQueuedNow {
                        target_request_id,
                        expected_version,
                    }
                };
                assert!(matches!(
                    issue(&rig, &session, action).await,
                    CommandEnding::QueueChanged { .. }
                ));
            }
        }
        waiting = check_history(&rig, &session, &pastes).await;
        *reach.entry(step).or_default() += 1;
    }
}

#[test]
fn generated_queue_histories_keep_every_accepted_paste_until_a_saved_ending() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    for seed in [0x134, RandomState::new().hash_one("queue histories")] {
        eprintln!("queue durability seed={seed:#x} cases=64");
        let mut reach = BTreeMap::new();
        let targets = [
            Step::ResumeBeforeOutsideEnd,
            Step::SendBeforeOutsideEnd,
            Step::SendBeforeServiceEnd,
            Step::Stop,
            Step::OutsideStop,
            Step::HandBackBehind,
            Step::Unload,
            Step::TurnAtClaim,
            Step::FailClaim,
            Step::FailPause,
        ];
        for (index, (target, cases)) in targets
            .into_iter()
            .map(|step| (Some(step), 5))
            .chain([(None, 14)])
            .enumerate()
        {
            let group_seed = seed ^ u64::try_from(index).expect("group");
            eprintln!("queue {target:?} seed={group_seed:#x} cases={cases}");
            hegel::Hegel::new(|case| runtime.block_on(Box::pin(history(case, target, &mut reach))))
                .settings(
                    hegel::Settings::new()
                        .test_cases(cases)
                        .seed(Some(group_seed)),
                )
                .run();
        }
        eprintln!("queue durability reach {reach:?}");
        assert_reach(&reach);
    }
}

fn assert_reach(reach: &BTreeMap<Step, usize>) {
    for step in [
        Step::Unload,
        Step::Reload,
        Step::RetryFault,
        Step::OutsideStop,
        Step::ResumeBeforeOutsideEnd,
        Step::SendBeforeOutsideEnd,
        Step::SendBeforeServiceEnd,
        Step::SecondStop,
        Step::RefusedStop,
        Step::LateEnd,
        Step::HandBackBehind,
        Step::ResumeDuringStop,
        Step::SendDuringStop,
        Step::Queue,
        Step::EndTurn,
        Step::TurnAtClaim,
        Step::Stop,
        Step::FailClaim,
        Step::FailPause,
        Step::Repair,
        Step::Restart,
        Step::Resume,
        Step::SendNow,
        Step::Delete,
    ] {
        assert!(
            reach.get(&step).is_some_and(|n| *n >= 5),
            "too few {step:?}: {reach:?}"
        );
    }
}
