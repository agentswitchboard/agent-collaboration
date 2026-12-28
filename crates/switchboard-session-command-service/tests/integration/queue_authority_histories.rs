//! Mix outages, restarts and releases while a turn runs, then change
//! the last word about the sender at a generated handover boundary.
use super::super::authority::{CHANGES, Change, FeedCut, reconnect_id, sender};
use super::super::{stage, two_kib_body};
use super::{Paste, Status, check_history, park, start_next};
use crate::support::authority_feed::{snapshot, sync};
use crate::support::command_rig::{Rig, turn, version, workspace};
use hegel::generators as gs;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use std::time::Duration;
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_command_service::CommandStep;
use switchboard_session_log::AdmittedPart;
use switchboard_session_ports::test_support::fixture_feed_epoch;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
enum Step {
    Queue,
    TicketExpires,
    CentralGoes,
    CentralReturns,
    Restart,
    Resume,
    SendNow,
    LastWord(Change),
}

async fn history(case: hegel::TestCase, change: Change, reach: &mut BTreeMap<Step, usize>) {
    let cut = Arc::new(FeedCut::default());
    let mut rig = Rig::open_with_steps(cut.clone()).await;
    let session = rig
        .add_session("authority-history", Some(&workspace(1)))
        .await;
    rig.agent.begin_turn(turn("long"));
    let mut pastes = Vec::new();
    let mut epoch = Some(fixture_feed_epoch());
    for index in 0..case.draw(gs::integers::<u8>().min_value(4).max_value(10)) {
        let step = if pastes.is_empty() {
            Step::Queue
        } else if epoch.is_none() {
            case.draw(gs::sampled_from(vec![
                Step::TicketExpires,
                Step::Restart,
                Step::CentralReturns,
            ]))
        } else {
            case.draw(gs::sampled_from(vec![
                Step::Queue,
                Step::TicketExpires,
                Step::Restart,
                Step::CentralGoes,
                Step::CentralReturns,
                Step::Resume,
                Step::SendNow,
            ]))
        };
        match step {
            Step::Queue => {
                let driver = sender(
                    epoch.clone().expect("ready"),
                    rig.now_ms() + 60_000,
                    1,
                    true,
                );
                let body = two_kib_body(index);
                let (id, answer) = Box::pin(stage(&rig, &driver, &session, &body)).await;
                assert!(matches!(answer, CommandEnding::Queued { .. }));
                let entries = rig.waiting(&session).await;
                let entry = entries
                    .iter()
                    .find(|e| e.request_id == id)
                    .expect("accepted");
                let [AdmittedPart::ByReference { body_ref, .. }] = entry.prompt.parts.as_slice()
                else {
                    panic!("paste")
                };
                let status = if pastes.iter().any(|p: &Paste| p.status == Status::Paused) {
                    Status::Paused
                } else {
                    Status::Waiting
                };
                pastes.push(Paste {
                    id,
                    body,
                    blob: body_ref.blob_id.clone(),
                    status,
                });
            }
            Step::TicketExpires => {
                rig.clock.advance(Duration::from_secs(3600)).expect("hour");
            }
            Step::CentralGoes => {
                rig.feed.link_lost();
                epoch = None;
            }
            Step::CentralReturns => {
                let next = if epoch == Some(reconnect_id()) {
                    fixture_feed_epoch()
                } else {
                    reconnect_id()
                };
                sync(&rig.feed, snapshot(next.clone()));
                epoch = Some(next);
            }
            Step::Restart => {
                rig = Box::pin(rig.restart()).await;
                epoch = Some(fixture_feed_epoch());
                park(&mut pastes);
            }
            Step::Resume | Step::SendNow => {
                let driver = sender(
                    epoch.clone().expect("ready"),
                    rig.now_ms() + 60_000,
                    1,
                    true,
                );
                let action = if step == Step::Resume {
                    for paste in &mut pastes {
                        paste.status = Status::Waiting;
                    }
                    CommandAction::ResumeQueue
                } else {
                    let target = case.draw(gs::sampled_from(rig.waiting(&session).await));
                    pastes
                        .iter_mut()
                        .find(|p| p.id == target.request_id)
                        .expect("accepted")
                        .status = Status::Waiting;
                    CommandAction::SendQueuedNow {
                        target_request_id: target.request_id,
                        expected_version: version(target.version),
                    }
                };
                let command = rig.command(&session, &rig.new_request_id(), action);
                assert!(matches!(
                    rig.ending(&driver, command).await,
                    CommandEnding::QueueChanged { .. }
                ));
            }
            Step::LastWord(_) => panic!("handover only"),
        }
        check_history(&rig, &session, &pastes).await;
        *reach.entry(step).or_default() += 1;
    }
    if !pastes.iter().any(|p| p.status == Status::Waiting) {
        sync(&rig.feed, snapshot(fixture_feed_epoch()));
        super::issue(&rig, &session, CommandAction::ResumeQueue).await;
        for paste in &mut pastes {
            paste.status = Status::Waiting;
        }
    }
    let at = case.draw(gs::sampled_from(vec![
        None,
        Some(CommandStep::PromptBodyRead),
        Some(CommandStep::ClaimFlushed),
    ]));
    if let Some(step) = at {
        if !rig.gate.authority_is_ready() {
            sync(&rig.feed, snapshot(fixture_feed_epoch()));
        }
        cut.arm(&rig, step, change);
    } else {
        change.apply(&rig.feed);
    }
    rig.end_turn(&session).await;
    assert!(cut.was_taken());
    if change.allows() {
        start_next(&mut pastes);
    } else if !change.waits_for_feed() {
        park(&mut pastes);
    }
    check_history(&rig, &session, &pastes).await;
    *reach.entry(Step::LastWord(change)).or_default() += 1;
}

#[test]
fn generated_authority_histories_only_start_a_prompt_under_unchanged_rights() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut reach = BTreeMap::new();
    for seed in [0x1345_u64, RandomState::new().hash_one("authority")] {
        // Generate schedules for every outcome. An unlucky draw must neither
        // omit a row nor turn the reachability assertion into a flaky test.
        eprintln!("authority histories seed={seed:#x} cases=8 per outcome");
        for (index, change) in CHANGES.into_iter().enumerate() {
            let row_seed = seed ^ u64::try_from(index).expect("row");
            hegel::Hegel::new(|case| runtime.block_on(Box::pin(history(case, change, &mut reach))))
                .settings(hegel::Settings::new().test_cases(8).seed(Some(row_seed)))
                .run();
        }
        eprintln!("authority histories cumulative reach {reach:?}");
    }
    for step in [
        Step::Queue,
        Step::TicketExpires,
        Step::Restart,
        Step::Resume,
        Step::SendNow,
        Step::CentralGoes,
        Step::CentralReturns,
    ]
    .into_iter()
    .chain(CHANGES.map(Step::LastWord))
    {
        assert!(reach.contains_key(&step), "not exercised: {step:?}");
    }
}
