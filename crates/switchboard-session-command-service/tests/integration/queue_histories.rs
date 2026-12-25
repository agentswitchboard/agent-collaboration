//! Queue durability against an independent model of accepted pastes and explicit releases.
use super::super::{stage, two_kib_body};
use super::{FAIL_CLAIM, FAIL_PAUSE, REPAIR_CLAIM, REPAIR_PAUSE, alter_log, issue, stop};
use crate::support::command_rig::{Rig, TestSession, driver, person, turn, version, workspace};
use hegel::generators as gs;
use std::collections::BTreeMap;
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_log::{AdmittedPart, BodyBlobRead, WaitingState};
use switchboard_session_payloads::{BodyBlobId, CommandReceiptState};
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Queue,
    EndTurn,
    Stop,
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

async fn check_history(rig: &Rig, session: &TestSession, pastes: &[Paste]) {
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
}

async fn history(case: hegel::TestCase, reach: &mut BTreeMap<Step, usize>) {
    let mut rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("history", Some(&shared)).await;
    let sender = driver(person(1), &shared);
    let mut pastes = Vec::<Paste>::new();
    let mut stopped = false;
    let mut owed = false;
    let mut repair = None;
    for index in 0..case.draw(gs::integers::<u8>().min_value(9).max_value(18)) {
        let running = rig.agent.running().is_some();
        let waiting = rig.waiting(&session).await;
        let mut choices = vec![Step::Queue, Step::Queue, Step::Restart];
        if running {
            choices.push(Step::EndTurn);
            if !stopped {
                choices.push(Step::Stop);
            }
            if pastes.iter().any(|p| p.status == Status::Waiting) {
                choices.push(if stopped {
                    Step::FailPause
                } else {
                    Step::FailClaim
                });
            }
        }
        if !waiting.is_empty() {
            choices.extend([Step::Delete, Step::Resume, Step::SendNow]);
        }
        let step = if repair.is_some() {
            Step::Repair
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
            }
            Step::FailPause | Step::FailClaim => {
                let (fail, undo) = if stopped {
                    (FAIL_PAUSE, REPAIR_PAUSE)
                } else {
                    (FAIL_CLAIM, REPAIR_CLAIM)
                };
                alter_log(&rig, fail).await;
                rig.end_turn(&session).await;
                owed = stopped;
                stopped = false;
                repair = Some(undo);
            }
            Step::Repair => {
                alter_log(&rig, repair.take().expect("fault")).await;
                rig.service.dispatch_waiting(&session.key).await;
                if owed {
                    park(&mut pastes);
                } else {
                    start_next(&mut pastes);
                }
                owed = false;
            }
            Step::EndTurn => {
                rig.end_turn(&session).await;
                if stopped {
                    park(&mut pastes);
                } else {
                    start_next(&mut pastes);
                }
                stopped = false;
            }
            Step::Restart => {
                rig.agent.end_turn();
                rig = Box::pin(rig.restart()).await;
                stopped = false;
                park(&mut pastes);
                rig.service.dispatch_waiting(&session.key).await;
            }
            Step::Resume => {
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
            Step::SendNow | Step::Delete => {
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
        check_history(&rig, &session, &pastes).await;
        *reach.entry(step).or_default() += 1;
    }
}

#[test]
fn generated_queue_histories_keep_every_accepted_paste_until_a_saved_ending() {
    let mut reach = BTreeMap::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    hegel::Hegel::new(|case| runtime.block_on(Box::pin(history(case, &mut reach))))
        .settings(hegel::Settings::new().test_cases(64).seed(Some(0x134)))
        .run();
    eprintln!("queue durability seed=0x134 cases=64 {reach:?}");
    for step in [
        Step::Queue,
        Step::EndTurn,
        Step::Stop,
        Step::FailClaim,
        Step::FailPause,
        Step::Repair,
        Step::Restart,
        Step::Resume,
        Step::SendNow,
        Step::Delete,
    ] {
        assert!(reach.contains_key(&step), "not exercised: {step:?}");
    }
}
