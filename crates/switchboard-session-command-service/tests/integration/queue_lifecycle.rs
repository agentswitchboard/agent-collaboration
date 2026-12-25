//! Queued prompts across close, archive, compaction and fork.
use super::{enqueue, issue, stop};
use crate::support::{
    command_rig::{Rig, TestSession, turn, version, workspace},
    made_up_agent::{MadeUpAgent, Placement},
};
use std::sync::{Arc, Mutex};
use switchboard_session_calls::{CommandAction as Action, CommandEnding as Ending};
use switchboard_session_command_service::{CommandStep, CommandStepProbe, ForkOutcome};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload, WaitingState};
use switchboard_session_payloads::CommandRefusalCode as Reason;
use workspace_ids::RequestId;

fn release(id: &RequestId, current: u32) -> Action {
    Action::SendQueuedNow {
        target_request_id: id.clone(),
        expected_version: version(current),
    }
}

async fn compact(rig: &Rig, session: &TestSession) {
    rig.agent.enable_compact();
    let reply = issue(rig, session, Action::CompactSession).await;
    assert!(
        matches!(&reply, Ending::CompactionStarted {turn_id,..} if Some(turn_id)==rig.agent.running().as_ref()),
        "{reply:?}"
    );
}

#[tokio::test]
async fn close_forgets_send_now_before_a_later_stop() {
    for release_other in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("close-stop", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("before-close"));
        let first = enqueue(&rig, &session, "first").await;
        let other = enqueue(&rig, &session, "other").await;
        stop(&rig, &session).await;
        assert!(matches!(
            issue(&rig, &session, release(&first, 1)).await,
            Ending::QueueChanged { .. }
        ));
        assert!(matches!(
            issue(&rig, &session, Action::CloseSession).await,
            Ending::Closed { .. }
        ));
        // A close may unload the owner before its turn-end notification arrives.
        if !release_other {
            let before = rig.newest(&session).await;
            rig.service
                .turn_ended(&session.key, &turn("before-close"))
                .await;
            assert_eq!(rig.newest(&session).await, before);
        }
        assert!(
            rig.waiting(&session)
                .await
                .iter()
                .all(|e| e.state == WaitingState::Paused)
        );
        compact(&rig, &session).await;
        stop(&rig, &session).await;
        if release_other {
            assert!(matches!(
                issue(&rig, &session, release(&other, 2)).await,
                Ending::QueueChanged { .. }
            ));
        }
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&first), 0);
        assert_eq!(
            rig.agent.prompt_calls_for(&other),
            usize::from(release_other)
        );
        assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
    }
}

#[tokio::test]
async fn unknown_capabilities_never_admit_a_steer() {
    use crate::support::command_rig::{auto, steer};
    let rig = Rig::open().await;
    let session = rig.add_session("unknown", Some(&workspace(1))).await;
    let busy = turn("busy");
    rig.agent.begin_turn(busy.clone());
    rig.agent
        .daily
        .unknown_capabilities
        .store(true, std::sync::atomic::Ordering::SeqCst);
    for action in [auto("auto"), steer("explicit", &busy)] {
        assert!(matches!(
            issue(&rig, &session, action).await,
            Ending::Refused {
                reason: Reason::SteerUnsupported,
                ..
            }
        ));
    }
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn release_never_loads_an_archived_or_externally_ended_session() {
    for archived_here in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("ended", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let id = enqueue(&rig, &session, "kept").await;
        if archived_here {
            assert!(matches!(
                issue(&rig, &session, Action::ArchiveSession).await,
                Ending::Archived { .. }
            ));
        } else {
            rig.agent.end_turn();
            rig.agent.set_loaded(false);
            rig.directory.settle(&session.address.session_id);
        }
        let before = rig.agent.calls();
        for action in [Action::ResumeQueue, release(&id, 1)] {
            assert!(matches!(
                issue(&rig, &session, action).await,
                Ending::Refused {
                    reason: Reason::SessionEnded,
                    ..
                }
            ));
            assert_eq!(rig.agent.calls(), before);
        }
    }
}

#[tokio::test]
async fn a_compaction_end_dispatches_unless_stopped() {
    for interrupted in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("compact", Some(&workspace(1))).await;
        compact(&rig, &session).await;
        let id = enqueue(&rig, &session, "after compact").await;
        if interrupted {
            stop(&rig, &session).await;
        }
        rig.end_turn(&session).await;
        if interrupted {
            assert_eq!(rig.agent.prompt_calls_for(&id), 0);
            assert!(
                matches!(rig.waiting(&session).await.as_slice(),[entry] if entry.state==WaitingState::Paused)
            );
        } else {
            assert_eq!(rig.agent.prompt_calls_for(&id), 1);
            assert!(rig.waiting(&session).await.is_empty());
        }
    }
}

#[derive(Default)]
struct CompactAtClaim(Mutex<Option<Arc<MadeUpAgent>>>);
impl CommandStepProbe for CompactAtClaim {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::ClaimFlushed
            && let Some(agent) = self.0.lock().expect("probe").take()
        {
            agent.begin_compaction(turn("compacting"));
            agent.set_placement(Placement::NotNow(Reason::TurnRunning));
        }
    }
}

#[tokio::test]
async fn a_prompt_handed_back_during_compaction_stays_with_the_parent_on_fork() {
    let probe = Arc::new(CompactAtClaim::default());
    let rig = Rig::open_with_steps(probe.clone()).await;
    let session = rig.add_session("parent", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("initial"));
    let id = enqueue(&rig, &session, "parent only").await;
    *probe.0.lock().expect("probe") = Some(rig.agent.clone());
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.running(), Some(turn("compacting")));
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    let events = rig
        .writer
        .request_events(&session.key, id.as_str())
        .await
        .expect("history");
    assert!(matches!(
        events.last().map(|e| &e.record.payload),
        Some(SessionLogEventPayload::Command {
            command: CommandEvent::HandedBack {
                entry_version: 2,
                reason: Reason::TurnRunning,
                ..
            }
        })
    ));
    let waiting = rig.waiting(&session).await;
    assert!(
        matches!(waiting.as_slice(),[entry] if entry.state==WaitingState::Queued && entry.request_id==id)
    );
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "child".parse().expect("child"),
    });
    assert!(matches!(
        issue(&rig, &session, Action::ForkSession { cut_item_id: None }).await,
        Ending::Forked { .. }
    ));
    let registrations = rig.central.registrations();
    let [child] = registrations.as_slice() else {
        panic!("expected one child")
    };
    assert_eq!(
        rig.writer
            .waiting_prompts(&child.child)
            .await
            .expect("child queue")
            .entry_count(),
        0
    );
    assert_eq!(rig.waiting(&session).await, waiting);
    assert_eq!(rig.rebuilt(&session).await, waiting);
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    assert_eq!(rig.agent.prompt_for(&id).expect("sent").text, "parent only");
}
