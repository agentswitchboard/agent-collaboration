//! Stops, lost availability and the next opportunity to dispatch.
use super::{issue, stage, stop, two_kib_body};
use crate::support::command_rig::{
    Rig, TestSession, driver, driver_in, interrupt, person, queue, turn, version, workspace,
};
use crate::support::made_up_agent::{AgentCall, MadeUpAgent, Placement};
use std::sync::{Arc, OnceLock};
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_command_service::{
    CommandStep, CommandStepProbe, RestoreOutcome, StopOutcome, TurnEnding,
};
use switchboard_session_log::{AdmittedPart, BodyBlobRead, WaitingState};
use switchboard_session_payloads::CommandRefusalCode as Code;
use switchboard_session_read_service::RevocationGate;
use workspace_ids::RequestId;

#[path = "queue_ordering.rs"]
mod ordering;

pub(super) async fn waiting_pastes(rig: &Rig, count: u8) -> (TestSession, Vec<RequestId>) {
    let shared = workspace(1);
    let session = rig.add_session("recovery", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let mut ids = Vec::new();
    for seed in 0..count {
        let (id, result) = stage(
            rig,
            &driver(person(1), &shared),
            &session,
            &two_kib_body(seed),
        )
        .await;
        assert!(matches!(result, CommandEnding::Queued { .. }));
        ids.push(id);
    }
    (session, ids)
}

pub(super) async fn check_pastes(
    rig: &Rig,
    session: &TestSession,
    ids: &[RequestId],
    sent: Option<&RequestId>,
) {
    check_pastes_with_runnable(rig, session, ids, sent, &[]).await;
}

pub(super) async fn check_pastes_with_runnable(
    rig: &Rig,
    session: &TestSession,
    ids: &[RequestId],
    sent: Option<&RequestId>,
    runnable: &[RequestId],
) {
    let waiting = rig.waiting(session).await;
    assert_eq!(waiting, rig.rebuilt(session).await);
    let mut entries = waiting.iter();
    for (index, id) in ids.iter().enumerate() {
        let body = two_kib_body(u8::try_from(index).expect("seed"));
        if Some(id) == sent {
            assert_eq!(rig.agent.prompt_calls_for(id), 1);
            assert_eq!(rig.agent.prompt_for(id).expect("delivered").text, body);
        } else {
            assert_eq!(rig.agent.prompt_calls_for(id), 0);
            let entry = entries.next().expect("still waiting");
            assert_eq!(entry.request_id, *id);
            assert_eq!(
                entry.state,
                if runnable.contains(id) {
                    WaitingState::Queued
                } else {
                    WaitingState::Paused
                }
            );
            let [AdmittedPart::ByReference { body_ref, .. }] = entry.prompt.parts.as_slice() else {
                panic!("missing reference")
            };
            assert!(
                matches!(rig.writer.read_body_blob(&session.key, &body_ref.blob_id, 0, None).await.expect("paste"),
                BodyBlobRead::Bytes {bytes, ..} if bytes == body.as_bytes())
            );
        }
    }
    assert!(entries.next().is_none());
}

fn send_now(ids: &[RequestId], current: u32) -> CommandAction {
    CommandAction::SendQueuedNow {
        target_request_id: ids.last().expect("target").clone(),
        expected_version: version(current),
    }
}

#[tokio::test]
async fn only_a_matching_cancellation_pauses_a_loaded_session() {
    for (name, outcome) in [
        ("other", TurnEnding::Cancelled),
        ("busy", TurnEnding::Failed),
        ("busy", TurnEnding::Finished),
    ] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, 1).await;
        rig.agent.remember_end(turn(name), outcome);
        rig.end_turn(&session).await;
        assert_eq!(
            rig.agent
                .prompt_for(ids.first().expect("paste"))
                .expect("sent")
                .text,
            two_kib_body(0)
        );
    }
}

#[tokio::test]
async fn multiple_named_releases_survive_a_failed_settlement_save() {
    let rig = Rig::open().await;
    let (session, ids) = waiting_pastes(&rig, 3).await;
    stop(&rig, &session).await;
    rig.agent.set_stop(StopOutcome::AlreadyStopping);
    stop(&rig, &session).await;
    for id in ids.iter().skip(1).rev() {
        let result = issue(
            &rig,
            &session,
            CommandAction::SendQueuedNow {
                target_request_id: id.clone(),
                expected_version: version(1),
            },
        )
        .await;
        assert!(matches!(result, CommandEnding::QueueChanged { .. }));
    }
    super::alter_log(&rig, super::FAIL_PAUSE).await;
    rig.end_turn(&session).await;
    rig.service.dispatch_waiting(&session.key).await;
    assert!(ids.iter().all(|id| rig.agent.prompt_calls_for(id) == 0));
    super::alter_log(&rig, super::REPAIR_PAUSE).await;
    rig.service.dispatch_waiting(&session.key).await;
    for (seed, id) in (1..3).zip(ids.iter().skip(1)) {
        assert_eq!(
            rig.agent.prompt_for(id).expect("released").text,
            two_kib_body(seed)
        );
        rig.end_turn(&session).await;
    }
    check_pastes(&rig, &session, &ids[..1], None).await;
}

#[derive(Default)]
struct EndAtHandBack(OnceLock<Arc<MadeUpAgent>>, OnceLock<()>);
impl CommandStepProbe for EndAtHandBack {
    fn reached(&self, step: CommandStep) {
        if let Some(agent) = self.0.get() {
            if step == CommandStep::ClaimFlushed && self.1.set(()).is_ok() {
                agent.begin_turn(turn("racing"));
            }
            if step == CommandStep::QueueChangeFlushed {
                assert_eq!(agent.end_turn(), Some(turn("racing")));
            }
        }
    }
}

#[tokio::test]
async fn a_turn_that_finishes_during_the_hand_back_does_not_strand_the_entry() {
    let probe = Arc::new(EndAtHandBack::default());
    let rig = Rig::open_with_steps(probe.clone()).await;
    let (session, ids) = waiting_pastes(&rig, 1).await;
    assert!(probe.0.set(rig.agent.clone()).is_ok());
    rig.agent
        .set_placement(Placement::NotNow(Code::TurnRunning));
    rig.end_turn(&session).await;
    let id = ids.first().expect("paste");
    assert_eq!(rig.agent.prompt_calls_for(id), 1);
    assert_eq!(
        rig.agent.prompt_for(id).expect("retried").text,
        two_kib_body(0)
    );
}

#[tokio::test]
async fn explicit_release_restores_before_changing_a_paused_queue() {
    for count in [1, 3] {
        for named in [true, false] {
            let rig = Rig::open().await;
            let (session, ids) = waiting_pastes(&rig, count).await;
            rig.agent.end_turn();
            let rig = Box::pin(rig.restart()).await;
            rig.agent.set_loaded(false);
            rig.agent
                .set_restore(RestoreOutcome::NotExact { detail: None });
            let before = rig.waiting(&session).await;
            let action = if named {
                send_now(&ids, 2)
            } else {
                CommandAction::ResumeQueue
            };
            let answer = issue(&rig, &session, action.clone()).await;
            assert!(
                matches!(
                    answer,
                    CommandEnding::Refused {
                        reason: Code::HistoryNotRestored,
                        ..
                    }
                ),
                "{answer:?}"
            );
            assert_eq!(rig.waiting(&session).await, before);
            check_pastes(&rig, &session, &ids, None).await;
            rig.agent.set_restore(RestoreOutcome::Restored);
            assert!(matches!(
                issue(&rig, &session, action).await,
                CommandEnding::QueueChanged { .. }
            ));
            let target = if named { ids.last() } else { ids.first() }.expect("target");
            if named {
                check_pastes(&rig, &session, &ids, Some(target)).await;
            } else {
                for (seed, id) in (0..count).zip(&ids) {
                    assert_eq!(
                        rig.agent.prompt_for(id).expect("sent").text,
                        two_kib_body(seed)
                    );
                    rig.end_turn(&session).await;
                }
            }
        }
    }
}

#[tokio::test]
async fn automatic_dispatch_parks_an_unloaded_session_but_idle_queue_restores() {
    for count in [1, 3] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, count).await;
        rig.agent.set_loaded(false);
        let head = rig.newest(&session).await;
        rig.end_turn(&session).await;
        assert_eq!(rig.newest(&session).await, head + 1, "pause without claim");
        assert!(rig.agent.calls().is_empty());
        check_pastes(&rig, &session, &ids, None).await;
    }
    let rig = Rig::open().await;
    let session = rig.add_session("idle", Some(&workspace(1))).await;
    rig.agent.set_loaded(false);
    assert!(matches!(
        issue(&rig, &session, queue("idle")).await,
        CommandEnding::Started { .. }
    ));
    assert!(matches!(
        rig.agent.calls().as_slice(),
        [AgentCall::Restore, AgentCall::Start { .. }]
    ));
}

#[tokio::test]
async fn a_second_refused_stop_does_not_clear_the_first_stop() {
    for count in [1, 3] {
        for first in [StopOutcome::Sent, StopOutcome::Lost] {
            let rig = Rig::open().await;
            let (session, ids) = waiting_pastes(&rig, count).await;
            rig.agent.set_stop(first);
            let action = interrupt(&turn("busy"));
            let result = issue(&rig, &session, action.clone()).await;
            assert!(matches!(
                (result, first),
                (CommandEnding::StopRequested { .. }, StopOutcome::Sent)
                    | (CommandEnding::MayHaveHappened { .. }, StopOutcome::Lost)
            ));
            rig.agent.set_stop(StopOutcome::TurnAlreadyEnded);
            assert!(matches!(
                issue(&rig, &session, action).await,
                CommandEnding::Refused { .. }
            ));
            assert_eq!(rig.agent.interrupts(), 2);
            rig.end_turn(&session).await;
            check_pastes(&rig, &session, &ids, None).await;
        }
    }
}

#[tokio::test]
async fn an_external_cancellation_is_a_stop_only_for_the_named_turn() {
    for count in [1, 3] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, count).await;
        rig.agent.remember_end(turn("busy"), TurnEnding::Cancelled);
        rig.end_turn(&session).await;
        check_pastes(&rig, &session, &ids, None).await;
    }
}

#[tokio::test]
async fn settling_a_stop_honours_the_later_release() {
    for count in [1, 3] {
        for named in [true, false] {
            let rig = Rig::open().await;
            let (session, ids) = waiting_pastes(&rig, count).await;
            stop(&rig, &session).await;
            let action = if named {
                send_now(&ids, 1)
            } else {
                CommandAction::ResumeQueue
            };
            assert!(matches!(
                issue(&rig, &session, action).await,
                CommandEnding::QueueChanged { .. }
            ));
            rig.end_turn(&session).await;
            if named {
                check_pastes(&rig, &session, &ids, ids.last()).await;
            } else {
                for (seed, id) in (0..count).zip(ids) {
                    assert_eq!(
                        rig.agent.prompt_for(&id).expect("sent").text,
                        two_kib_body(seed)
                    );
                    rig.end_turn(&session).await;
                }
            }
        }
    }
}

#[derive(Default)]
struct LoseAuthority(OnceLock<Arc<RevocationGate>>, OnceLock<()>);
impl CommandStepProbe for LoseAuthority {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::ClaimFlushed
            && let Some(gate) = self.0.get()
            && self.1.set(()).is_ok()
        {
            gate.authority_lost();
        }
    }
}

#[tokio::test]
async fn losing_central_after_claim_hands_back_without_parking() {
    for count in [1, 3] {
        let probe = Arc::new(LoseAuthority::default());
        let rig = Rig::open_with_steps(probe.clone()).await;
        let (session, ids) = waiting_pastes(&rig, count).await;
        assert!(probe.0.set(rig.gate.clone()).is_ok());
        rig.end_turn(&session).await;
        check_pastes_with_runnable(&rig, &session, &ids, None, &ids).await;
        use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
        let first = ids.first().expect("first");
        let events = rig
            .writer
            .request_events(&session.key, first.as_str())
            .await
            .expect("events");
        assert!(matches!(
            events.last().map(|event| &event.record.payload),
            Some(SessionLogEventPayload::Command {
                command: CommandEvent::HandedBack {
                    entry_version: 2,
                    ..
                }
            })
        ));
        let new_feed: workspace_ids::TicketAuthoritySyncId = "019abcde-f001-7a23-8b45-6789abcdef45"
            .parse()
            .expect("new feed session");
        crate::support::authority_feed::sync(
            &rig.feed,
            crate::support::authority_feed::snapshot(new_feed.clone()),
        );
        let sender = driver_in(new_feed, person(1), &workspace(1));
        let resume = rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue);
        assert!(matches!(
            rig.ending(&sender, resume).await,
            CommandEnding::QueueChanged { .. }
        ));
        assert_eq!(
            rig.agent.prompt_for(first).expect("recovered").text,
            two_kib_body(0)
        );
    }
}

#[tokio::test]
async fn dispatch_after_a_missed_turn_end_settles_only_a_stale_fence() {
    for count in [1, 3] {
        let rig = Rig::open().await;
        let (session, ids) = waiting_pastes(&rig, count).await;
        stop(&rig, &session).await;
        rig.service.dispatch_waiting(&session.key).await;
        assert!(
            rig.waiting(&session)
                .await
                .iter()
                .all(|e| e.state == WaitingState::Queued)
        );
        rig.agent.end_turn();
        rig.service.dispatch_waiting(&session.key).await;
        check_pastes(&rig, &session, &ids, None).await;
        issue(&rig, &session, CommandAction::ResumeQueue).await;
        assert_eq!(
            rig.agent
                .prompt_for(ids.first().expect("first"))
                .expect("sent")
                .text,
            two_kib_body(0)
        );
    }
}

#[derive(Default)]
struct BusyAtClaim(OnceLock<Arc<MadeUpAgent>>);
impl CommandStepProbe for BusyAtClaim {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::ClaimFlushed
            && let Some(agent) = self.0.get()
        {
            agent.set_placement(Placement::NotNow(Code::TurnRunning));
        }
    }
}

#[tokio::test]
async fn busy_without_a_running_turn_gets_only_one_retry() {
    for count in [1, 3] {
        for twice in [false, true] {
            let probe = Arc::new(BusyAtClaim::default());
            let rig = Rig::open_with_steps(probe.clone()).await;
            let (session, ids) = waiting_pastes(&rig, count).await;
            if twice {
                assert!(probe.0.set(rig.agent.clone()).is_ok());
            }
            rig.agent
                .set_placement(Placement::NotNow(Code::TurnRunning));
            rig.end_turn(&session).await;
            if twice {
                check_pastes(&rig, &session, &ids, None).await;
                assert_eq!(
                    rig.waiting(&session).await.first().expect("first").version,
                    4
                );
            } else {
                assert_eq!(
                    rig.agent
                        .prompt_for(ids.first().expect("first"))
                        .expect("started")
                        .text,
                    two_kib_body(0)
                );
            }
        }
    }
}
