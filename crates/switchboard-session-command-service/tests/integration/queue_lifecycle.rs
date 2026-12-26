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
        assert!(matches!(
            issue(&rig, &session, Action::ReopenSession).await,
            Ending::Reopened { .. }
        ));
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
            rig.agent.refuse_new_work(Reason::SessionEnded);
        }
        let before = rig.agent.calls();
        for action in [Action::ResumeQueue, release(&id, 1)] {
            assert!(matches!(
                issue(&rig, &session, action).await,
                Ending::Refused {
                    reason,
                    ..
                } if reason == if archived_here {Reason::SessionArchived} else {Reason::SessionEnded}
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

#[tokio::test]
async fn compaction_after_an_unobserved_stop_runs_only_its_own_follower() {
    let rig = Rig::open().await;
    let session = rig
        .add_session("compact-after-stop", Some(&workspace(1)))
        .await;
    rig.agent.begin_turn(turn("old"));
    let old = enqueue(&rig, &session, "before stop").await;
    rig.agent.begin_external_stop();
    let ended = rig.agent.end_turn().expect("outside stop");

    compact(&rig, &session).await;
    let next = enqueue(&rig, &session, "after compaction").await;
    rig.service.turn_ended(&session.key, &ended).await;
    rig.end_turn(&session).await;

    assert_eq!(rig.agent.prompt_calls_for(&old), 0);
    assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    assert_eq!(
        rig.agent.prompt_for(&next).expect("sent").text,
        "after compaction"
    );
    let waiting = rig.waiting(&session).await;
    assert!(
        matches!(waiting.as_slice(), [entry] if entry.request_id == old && entry.state == WaitingState::Paused)
    );
    assert_eq!(rig.rebuilt(&session).await, waiting);
}

#[tokio::test]
async fn reconnect_after_close_leaves_the_queue_parked() {
    reconnect_after_close(false).await;
}

#[tokio::test]
async fn reconnect_after_refused_close_runs_the_waiting_prompt() {
    reconnect_after_close(true).await;
}

async fn reconnect_after_close(refused: bool) {
    use super::authority::{Change, reconnect_id};
    use super::recording::Watches;
    use super::recovery::{check_pastes, waiting_pastes};
    use crate::support::authority_feed::{snapshot, sync};
    use crate::support::command_rig::{driver_in, person};
    use central_link_protocol::ticket_authority_feed::AuthorityFloor;
    use switchboard_session_command_service::ControlOutcome;
    use switchboard_session_ports::test_support::fixture_feed_epoch;

    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 1).await;
    Change::Offline.apply(&rig.feed);
    rig.end_turn(&session).await;
    super::recovery::check_pastes_with_runnable(&rig, &session, &ids, None, &ids).await;

    // A second driver can close while the original sender's floor is still missing.
    let mut partial = snapshot(reconnect_id());
    partial.floors.retain(|floor| {
        !matches!(floor,
        AuthorityFloor::Person { person_id, .. } if *person_id == person(1))
    });
    sync(&rig.feed, partial);
    let sender = driver_in(reconnect_id(), person(2), &workspace(1));
    if refused {
        *rig.agent.daily.close.lock().expect("close") = Some(ControlOutcome::Refused(
            switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
        ));
    }
    let request = rig.command(&session, &rig.new_request_id(), Action::CloseSession);
    let answer = rig.ending(&sender, request).await;
    if refused {
        assert!(matches!(
            answer,
            Ending::Refused {
                reason: Reason::PermissionWithdrawn,
                ..
            }
        ));
    } else {
        assert!(matches!(answer, Ending::Closed { .. }));
        // Reopening elsewhere must not revive the old automatic release.
        rig.agent.set_loaded(true);
    }
    super::recovery::check_pastes_with_runnable(
        &rig,
        &session,
        &ids,
        None,
        if refused { &ids } else { &[] },
    )
    .await;
    let watches = Watches::start(&rig);
    sync(&rig.feed, snapshot(fixture_feed_epoch()));
    if refused {
        for _ in 0..100_000 {
            if rig.agent.running().is_some() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            rig.agent.running().is_some(),
            "ready listener did not release the prompt"
        );
    } else {
        rig.service.dispatch_waiting(&session.key).await;
    }
    watches.close().await;
    check_pastes(
        &rig,
        &session,
        &ids,
        if refused { ids.first() } else { None },
    )
    .await;
}

async fn idle_reopen_before_recovery(authority: bool) {
    use super::recording::{fall_behind, save_title};
    use crate::support::authority_feed::{snapshot, sync};
    use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
    use switchboard_session_command_service::{CommandAgentPort, ControlOutcome, SessionControl};

    let rig = Rig::open().await;
    let session = rig.add_session("other-door", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "waiting").await;
    if authority {
        rig.feed.link_lost();
    } else {
        fall_behind(&rig, &session).await;
    }
    rig.end_turn(&session).await;
    let expected = WaitingState::Queued;
    assert!(matches!(rig.waiting(&session).await.as_slice(), [e] if e.state == expected));
    for change in [SessionControl::Close, SessionControl::Reopen] {
        assert_eq!(
            rig.agent.save_control(&session.key, change).await,
            ControlOutcome::Saved
        );
    }
    rig.agent.set_loaded(true);
    if authority {
        sync(&rig.feed, snapshot(super::authority::reconnect_id()));
    } else {
        save_title(&rig, &session).await.expect("recovered");
    }
    rig.service.dispatch_waiting(&session.key).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [e] if e.state == WaitingState::Paused)
    );
    let epoch = if authority {
        super::authority::reconnect_id()
    } else {
        switchboard_session_ports::test_support::fixture_feed_epoch()
    };
    let current = super::authority::sender(epoch, rig.now_ms() + 60_000, 1, true);
    let resume = rig.command(&session, &rig.new_request_id(), Action::ResumeQueue);
    assert!(matches!(
        rig.ending(&current, resume).await,
        Ending::QueueChanged { .. }
    ));
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
}

#[tokio::test]
async fn idle_reopen_before_authority_recovery() {
    idle_reopen_before_recovery(true).await;
}

#[tokio::test]
async fn idle_reopen_before_recording_recovery() {
    idle_reopen_before_recovery(false).await;
}

#[tokio::test]
async fn expired_reopen_does_not_touch_the_waiting_list() {
    use crate::support::command_rig::{driver, person};
    let rig = Rig::open().await;
    let session = rig.add_session("expired", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    enqueue(&rig, &session, "untouched").await;
    rig.agent.refuse_new_work(Reason::SessionClosed);
    let before = rig.waiting(&session).await;
    let mut request = rig.command(&session, &rig.new_request_id(), Action::ReopenSession);
    request.expires_at_ms = rig.now_ms();
    let reply = rig.ending(&driver(person(1), &workspace(1)), request).await;
    assert!(
        matches!(
            reply,
            Ending::Refused {
                reason: Reason::RequestExpired,
                ..
            }
        ),
        "{reply:?}"
    );
    assert_eq!(rig.waiting(&session).await, before);
}

#[tokio::test]
async fn withdrawal_at_archive_pause_releases_only_what_this_attempt_paused() {
    use super::authority::{Change, FeedCut};
    use crate::support::command_rig::{driver, person};
    use switchboard_session_payloads::CommandReceiptState;
    let cut = Arc::new(FeedCut::default());
    let rig = Rig::open_with_steps(cut.clone()).await;
    let session = rig.add_session("withdrawn", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "preserved").await;
    let request = rig.command(&session, &rig.new_request_id(), Action::ArchiveSession);
    cut.arm(&rig, CommandStep::QueueChangeFlushed, Change::Removed);
    let reply = rig
        .ending(&driver(person(1), &workspace(1)), request.clone())
        .await;
    assert!(cut.was_taken());
    assert!(
        matches!(
            reply,
            Ending::Refused {
                reason: Reason::PermissionWithdrawn,
                ..
            }
        ),
        "{reply:?}"
    );
    let receipt = rig
        .writer
        .receipt(&session.key, request.request_id.as_str())
        .await
        .expect("read")
        .expect("claim");
    assert_eq!(receipt.state, CommandReceiptState::FailedBeforeEffect);
    assert_eq!(receipt.refusal, Some(Reason::PermissionWithdrawn));
    assert_eq!(
        rig.central.ends.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [e] if e.request_id == id && e.state == WaitingState::Queued && e.version == 3)
    );
}

#[tokio::test]
async fn a_direct_prompt_after_an_unobserved_close_does_not_release_older_entries() {
    use crate::support::command_rig::auto;
    use switchboard_session_command_service::{CommandAgentPort, ControlOutcome, SessionControl};
    let rig = Rig::open().await;
    let session = rig.add_session("direct", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let old = enqueue(&rig, &session, "before").await;
    for control in [SessionControl::Close, SessionControl::Reopen] {
        assert_eq!(
            rig.agent.save_control(&session.key, control).await,
            ControlOutcome::Saved
        );
    }
    assert!(matches!(
        issue(&rig, &session, auto("direct")).await,
        Ending::Started { .. }
    ));
    let new = enqueue(&rig, &session, "after").await;
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&old), 0);
    assert_eq!(rig.agent.prompt_calls_for(&new), 0);
    assert!(
        matches!(rig.waiting(&session).await.as_slice(), [a,b] if a.request_id==old && b.request_id==new && a.state==WaitingState::Paused && b.state==WaitingState::Paused)
    );
}
