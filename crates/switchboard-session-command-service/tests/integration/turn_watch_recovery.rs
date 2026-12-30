//! Force the ordering between log saves, live subscription and publication
//! of the owner's snapshot. Only the watcher may dispatch after a turn end.
mod snapshot_agent;

use self::snapshot_agent::{BUDGET, SnapshotAgent};
use crate::support::{
    command_rig::{
        RESTARTED_RUN, RUN, Rig, TestSession, driver, person, queue, session_key, turn, version,
        workspace,
    },
    made_up_agent::{AgentCall, CallHold},
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use router_clock::RuntimeClock;
use std::{
    collections::VecDeque,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_command_service::{TurnEndRequests, TurnEnding, turn_end_channel};
use switchboard_session_log::{SessionLogEventPayload as Event, TurnEndOutcome, WaitingState};
use switchboard_session_payloads::{TurnId, WaitingReason};
use switchboard_session_read_service::WaitingReasonPort;
use tokio::sync::broadcast::error::TryRecvError;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::RequestId;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Race {
    AlreadyIdle,
    EndBeforeAttach,
    LiveEnd,
    Lagged,
    MissingLog,
    Deadline,
    Restart,
}

impl Race {
    const fn label(self) -> &'static str {
        match self {
            Self::AlreadyIdle => "end before subscription",
            Self::EndBeforeAttach => "missed end and late snapshot",
            Self::LiveEnd => "live end and late snapshot",
            Self::Lagged => "lag and late snapshot",
            Self::MissingLog => "reattach after missing log",
            Self::Deadline => "snapshot deadline",
            Self::Restart => "restart pause",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Edit {
    Enqueue,
    Delete,
    PullBack,
}

// The model knows only the sender's commands, consent to run and the
// terminal outcome. It never reads the agent or the durable queue.
#[derive(Default)]
struct QueueModel {
    waiting: VecDeque<RequestId>,
    sent: Vec<RequestId>,
    paused: Option<WaitingReason>,
}

impl QueueModel {
    fn settle(&mut self, ending: TurnEnding) {
        if ending == TurnEnding::Cancelled {
            self.paused = Some(WaitingReason::Stopped);
        } else {
            self.sent
                .push(self.waiting.pop_front().expect("queued work"));
        }
    }

    async fn check(&self, rig: &Rig, session: &TestSession) {
        let waiting = rig.waiting(session).await;
        assert_eq!(waiting, rig.rebuilt(session).await);
        assert_eq!(waiting.len(), self.waiting.len());
        for (row, expected) in waiting.iter().zip(&self.waiting) {
            assert_eq!(&row.request_id, expected);
            assert_eq!(row.hold_reason, self.paused);
            assert_eq!(
                row.state,
                if self.paused.is_some() {
                    WaitingState::Paused
                } else {
                    WaitingState::Queued
                }
            );
        }
        let delivered: Vec<_> = rig
            .agent
            .calls()
            .into_iter()
            .map(|call| {
                let AgentCall::Start {
                    request_id,
                    running_at_call: None,
                    ..
                } = call
                else {
                    panic!("unexpected effect or overlapping turns: {call:?}");
                };
                request_id
            })
            .collect();
        assert_eq!(delivered, self.sent);
    }

    async fn edit(&mut self, rig: &Rig, session: &TestSession, edit: Edit) {
        let request = rig.new_request_id();
        let action = match edit {
            Edit::Enqueue => {
                self.waiting.push_back(request.clone());
                queue("follow-up")
            }
            Edit::Delete => CommandAction::DeleteQueued {
                target_request_id: self.waiting.pop_front().expect("entry to delete"),
                expected_version: version(1),
            },
            Edit::PullBack => CommandAction::PullBackQueued {
                target_request_id: self.waiting.pop_back().expect("entry to pull back"),
                expected_version: version(1),
            },
        };
        let answer = rig
            .ending(
                &driver(person(1), &workspace(1)),
                rig.command(session, &request, action),
            )
            .await;
        assert!(
            matches!(
                (edit, &answer),
                (Edit::Enqueue, CommandEnding::Queued { .. })
                    | (
                        Edit::Delete | Edit::PullBack,
                        CommandEnding::QueueChanged { .. }
                    )
            ),
            "{answer:?}"
        );
        self.check(rig, session).await;
    }
}

#[derive(Default)]
struct Listeners {
    tasks: TaskTracker,
    stop: CancellationToken,
}

impl Listeners {
    fn start(&self, rig: &Rig, requests: TurnEndRequests) {
        self.tasks.spawn(requests.run(
            rig.service.clone(),
            rig.writer.clone(),
            self.stop.clone(),
            self.tasks.clone(),
        ));
    }
    async fn stop(self) {
        self.stop.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }
}

async fn save(rig: &Rig, session: &TestSession, event: Event) {
    rig.writer
        .commit_events(session.key.clone(), None, vec![rig.writer.new_event(event)])
        .await
        .expect("turn saved");
}

async fn save_end(rig: &Rig, session: &TestSession, id: &TurnId) {
    save(
        rig,
        session,
        Event::TurnEnded {
            turn_id: id.clone(),
            outcome: TurnEndOutcome::Ended,
        },
    )
    .await;
    assert_eq!(
        rig.writer
            .turn_end_outcome(&session.key, id)
            .await
            .expect("turn read"),
        Some(TurnEndOutcome::Ended)
    );
}

// A dropped notification must fail locally, even without the CI runner's
// process deadline. A read never advances the clock or wakes the queue.
async fn observe(rig: &Rig, what: &str, signal: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        () = signal => {}
        () = async {
            let key = session_key("watch");
            for _ in 0..4096 {
                rig.writer.saved_head(&key).await.expect("read progress");
            }
        } => panic!("watch did not reach {what}"),
    }
}

// While the watcher places the first prompt, the agent's new turn ends.
// Force enough additional events to evict the end, proving the loss with
// a second receiver attached immediately before the end.
async fn overflow_during_placement(rig: &Rig, session: &TestSession, hold: &CallHold) {
    observe(rig, "first placement", hold.arrived()).await;
    let id = rig.agent.running().expect("turn accepted during placement");
    save(
        rig,
        session,
        Event::TurnStarted {
            turn_id: id.clone(),
        },
    )
    .await;
    let mut observer = rig
        .writer
        .subscribe_live(&session.key)
        .expect("observer")
        .changes;
    save_end(rig, session, &id).await;
    let titles = (0..1024)
        .map(|n| {
            rig.writer.new_event(Event::TitleChanged {
                title: format!("title-{n}"),
            })
        })
        .collect();
    rig.writer
        .commit_events(session.key.clone(), None, titles)
        .await
        .expect("fill the live stream");
    assert!(matches!(observer.try_recv(), Err(TryRecvError::Lagged(_))));
    hold.release();
}

async fn after_pass(rig: &Rig, session: &TestSession, agent: &SnapshotAgent) {
    // An observed live read or snapshot wait takes place under this lock.
    // Reacquiring it makes both the saved queue and the wait reason stable.
    tokio::select! {
        biased;
        () = agent.settling.notified() => panic!("waited without a matching end or charged two budgets"),
        guard = rig.service.hold_command_owner_for_test(&session.key) => drop(guard),
    }
}

fn publish_end(rig: &Rig, ending: TurnEnding) {
    if ending == TurnEnding::Cancelled {
        rig.agent.begin_external_stop();
    }
    let id = rig.agent.end_turn().expect("active turn");
    if ending == TurnEnding::Failed {
        rig.agent.remember_end(id, ending);
    }
}

async fn exercise(race: Race, ending: TurnEnding, edits: Vec<Edit>, delay_ms: u64) {
    let mut rig = Rig::open().await;
    let (watches, requests) = turn_end_channel();
    let listeners = Listeners::default();
    let mut requests = Some(requests);
    let mut agent = SnapshotAgent::install(
        &mut rig,
        RUN,
        (race == Race::MissingLog).then(|| watches.clone()),
    );
    if race == Race::MissingLog {
        listeners.start(&rig, requests.take().expect("early listener"));
        let key = session_key("watch");
        assert!(rig.writer.saved_head(&key).await.expect("read").is_none());
        watches.watch(&key);
        observe(&rig, "early subscription", agent.subscribed.notified()).await;
        // Only the request loop and recording listener survive a missing head.
        observe(&rig, "missing-head exit", async {
            while listeners.tasks.len() > 2 {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(listeners.tasks.len(), 2);
        agent.expect_missing_head();
    }
    let session = rig.add_session("watch", Some(&workspace(1))).await;
    let first = turn("running");
    rig.agent.begin_turn(first.clone());
    save(
        &rig,
        &session,
        Event::TurnStarted {
            turn_id: first.clone(),
        },
    )
    .await;
    let mut model = QueueModel::default();
    model.edit(&rig, &session, Edit::Enqueue).await;
    for edit in edits {
        model.edit(&rig, &session, edit).await;
    }
    if race == Race::MissingLog {
        assert_eq!(agent.requests.load(Ordering::SeqCst), 1);
    }
    if race == Race::Lagged {
        model.edit(&rig, &session, Edit::Enqueue).await;
    }
    let hold = Arc::new(CallHold::default());
    match race {
        Race::Restart => {
            rig = rig.restart().await;
            publish_end(&rig, TurnEnding::Finished);
            agent = SnapshotAgent::install(&mut rig, RESTARTED_RUN, None);
            model.paused = Some(WaitingReason::Restarted);
        }
        Race::AlreadyIdle | Race::Lagged => {
            publish_end(&rig, TurnEnding::Finished);
            save_end(&rig, &session, &first).await;
            if race == Race::Lagged {
                *rig.agent.placement_hold.lock().expect("placement") = Some(hold.clone());
            }
            model.settle(TurnEnding::Finished);
        }
        Race::EndBeforeAttach => save_end(&rig, &session, &first).await,
        Race::LiveEnd | Race::MissingLog | Race::Deadline => {}
    }
    if let Some(requests) = requests {
        // No explicit watch request here. A waiting session without a placement
        // must be discovered by the startup scan, including after restart.
        assert!(
            rig.writer
                .sessions_with_placed_prompts()
                .await
                .expect("placed")
                .is_empty()
        );
        listeners.start(&rig, requests);
    }
    observe(&rig, "subscription", agent.subscribed.notified()).await;
    observe(
        &rig,
        "initial reconciliation",
        agent.initial_read.notified(),
    )
    .await;
    match race {
        Race::LiveEnd | Race::MissingLog | Race::Deadline => {
            after_pass(&rig, &session, &agent).await;
            model.check(&rig, &session).await;
            save_end(&rig, &session, &first).await;
        }
        Race::Lagged => overflow_during_placement(&rig, &session, &hold).await,
        Race::Restart | Race::AlreadyIdle | Race::EndBeforeAttach => {}
    }
    if !matches!(race, Race::AlreadyIdle | Race::Restart) {
        observe(
            &rig,
            "wait for matching snapshot",
            agent.settling.notified(),
        )
        .await;
        observe(
            &rig,
            "deadline registration",
            rig.clock
                .not_due_check_now(rig.clock.monotonic_now() + BUDGET),
        )
        .await;
        model.check(&rig, &session).await;
        if race == Race::Deadline {
            rig.clock.advance(BUDGET).expect("deadline");
            observe(&rig, "snapshot deadline", agent.expired.notified()).await;
        } else {
            rig.clock
                .advance(Duration::from_millis(delay_ms))
                .expect("before deadline");
            publish_end(&rig, ending);
            agent.published.notify_one();
            model.settle(ending);
        }
    }
    after_pass(&rig, &session, &agent).await;
    model.check(&rig, &session).await;
    if race == Race::Deadline {
        let reason = rig.service.subscribe(&session.key);
        assert_eq!(
            reason.borrow().as_ref().map(|wait| wait.reason),
            Some(WaitingReason::TurnRunning)
        );
    }
    listeners.stop().await;
    rig.close().await;
}

#[tokio::test]
async fn a_turn_ended_before_attachment_runs_the_waiting_prompt() {
    exercise(Race::AlreadyIdle, TurnEnding::Finished, vec![], 0).await;
}

#[tokio::test]
async fn running_at_attachment_waits_for_the_matching_end_and_snapshot() {
    exercise(Race::LiveEnd, TurnEnding::Finished, vec![], 4999).await;
}

#[tokio::test]
async fn missing_the_end_and_seeing_a_stale_snapshot_still_advances_the_queue() {
    exercise(Race::EndBeforeAttach, TurnEnding::Finished, vec![], 1).await;
}

#[tokio::test]
async fn lagged_end_reconciles_the_saved_turn_before_dispatch() {
    exercise(Race::Lagged, TurnEnding::Finished, vec![], 1).await;
}

#[tokio::test]
async fn a_queue_save_reattaches_after_an_early_watch_found_no_log() {
    exercise(Race::MissingLog, TurnEnding::Finished, vec![], 1).await;
}

#[tokio::test]
async fn startup_attachment_preserves_the_restart_pause() {
    exercise(Race::Restart, TurnEnding::Finished, vec![], 0).await;
}

#[tokio::test]
async fn a_late_outside_cancellation_parks_the_queue() {
    exercise(Race::LiveEnd, TurnEnding::Cancelled, vec![], 4999).await;
}

#[tokio::test]
async fn a_stalled_snapshot_exhausts_one_budget_and_keeps_the_prompt_queued() {
    exercise(Race::Deadline, TurnEnding::Finished, vec![], 0).await;
}

#[test]
fn generated_queue_edits_and_watch_schedules_preserve_the_runnable_fifo() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let mut reach = ReachTracker::new(&[
        "end before subscription",
        "missed end and late snapshot",
        "live end and late snapshot",
        "lag and late snapshot",
        "reattach after missing log",
        "snapshot deadline",
        "restart pause",
        "outside stop",
        "failed turn",
        "genuinely running",
    ]);
    hegel::Hegel::new(|case| {
        let race = match case.draw(gs::integers::<u8>().max_value(6)) {
            0 => Race::AlreadyIdle,
            1 => Race::EndBeforeAttach,
            2 => Race::LiveEnd,
            3 => Race::Lagged,
            4 => Race::MissingLog,
            5 => Race::Deadline,
            _ => Race::Restart,
        };
        let ending = match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => TurnEnding::Finished,
            1 => TurnEnding::Cancelled,
            _ => TurnEnding::Failed,
        };
        let mut edits = Vec::new();
        let mut count = 1;
        if race != Race::MissingLog {
            for _ in 0..case.draw(gs::integers::<u8>().max_value(5)) {
                let edit = match case.draw(gs::integers::<u8>().max_value(2)) {
                    0 if count > 1 => Edit::Delete,
                    1 if count > 1 => Edit::PullBack,
                    _ => Edit::Enqueue,
                };
                count += if matches!(edit, Edit::Enqueue) { 1 } else { -1 };
                edits.push(edit);
            }
        }
        let delay = case.draw(gs::integers::<u64>().max_value(4999));
        runtime.block_on(exercise(race, ending, edits, delay));
        reach.mark(race.label());
        if matches!(race, Race::LiveEnd | Race::MissingLog | Race::Deadline) {
            reach.mark("genuinely running");
        }
        if matches!(
            race,
            Race::EndBeforeAttach | Race::LiveEnd | Race::Lagged | Race::MissingLog
        ) {
            match ending {
                TurnEnding::Cancelled => reach.mark("outside stop"),
                TurnEnding::Failed => reach.mark("failed turn"),
                TurnEnding::Finished => {}
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(0x7416)))
    .run();
    eprintln!("{reach:?}");
    reach.assert_all_reached();
}
