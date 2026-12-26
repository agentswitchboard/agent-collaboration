//! Faults on a real waiting list. The fault is confined to the rig's SQLite file.
use super::{stage, two_kib_body, waiting_body};
use crate::support::{
    command_rig::{Rig, TestSession, driver, interrupt, person, queue, turn, version, workspace},
    made_up_agent::Placement,
};
use sqlx::{Connection, SqliteConnection};
use std::sync::{Arc, OnceLock};
use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_command_service::{CommandStep, CommandStepProbe};
use switchboard_session_log::{BodyBlobRead, WaitingState};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode};
use switchboard_session_read_service::RevocationGate;
use workspace_ids::RequestId;

#[path = "queue_authority.rs"]
mod authority;
#[path = "queue_handback.rs"]
mod handback;
#[path = "queue_histories.rs"]
mod histories;
#[path = "queue_interleavings.rs"]
mod interleavings;
#[path = "queue_lifecycle.rs"]
mod lifecycle;
#[path = "queue_recording.rs"]
mod recording;
#[path = "queue_recovery.rs"]
mod recovery;
#[path = "queue_unreadable.rs"]
mod unreadable;

async fn alter_log(rig: &Rig, sql: &'static str) {
    let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("fixture database");
    sqlx::raw_sql(sql)
        .execute(&mut db)
        .await
        .expect("fixture change");
    db.close().await.expect("close");
}

const FAIL_PAUSE: &str =
    "CREATE TRIGGER refuse_pause BEFORE UPDATE OF paused ON session_waiting_prompts
    WHEN NEW.paused = 1 BEGIN SELECT RAISE(ABORT, 'pause refused'); END;";
const REPAIR_PAUSE: &str = "DROP TRIGGER refuse_pause";
const FAIL_CLAIM: &str = "CREATE TRIGGER refuse_claim BEFORE UPDATE ON session_command_receipts
    WHEN NEW.receipt_state = 'claimed' BEGIN SELECT RAISE(ABORT, 'claim refused'); END;";
const REPAIR_CLAIM: &str = "DROP TRIGGER refuse_claim";

async fn issue(rig: &Rig, session: &TestSession, action: CommandAction) -> CommandEnding {
    rig.ending(
        &driver(person(1), &workspace(1)),
        rig.command(session, &rig.new_request_id(), action),
    )
    .await
}

async fn enqueue(rig: &Rig, session: &TestSession, words: &str) -> RequestId {
    let id = rig.new_request_id();
    let result = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(session, &id, queue(words)),
        )
        .await;
    assert!(matches!(result, CommandEnding::Queued { .. }), "{result:?}");
    id
}

async fn stop(rig: &Rig, session: &TestSession) {
    let running = rig.agent.running().expect("running");
    assert!(
        matches!(issue(rig, session, interrupt(&running)).await, CommandEnding::StopRequested { turn_id, .. } if turn_id == running)
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Failure {
    Withdrawn,
    AfterBodyRead,
    BodyUnavailable,
    BodyReadWithWritableLog,
    Claim,
    AfterClaim,
    AgentRefused,
}

struct WithdrawSender {
    failure: Failure,
    gate: OnceLock<Arc<RevocationGate>>,
}

impl CommandStepProbe for WithdrawSender {
    fn reached(&self, step: CommandStep) {
        if matches!(
            (self.failure, step),
            (Failure::AfterBodyRead, CommandStep::PromptBodyRead)
                | (Failure::AfterClaim, CommandStep::ClaimFlushed)
        ) && let Some(gate) = self.gate.get()
        {
            gate.advance_person_revision(&person(2), 2);
        }
    }
}

#[tokio::test]
async fn failed_refusal_or_claim_keeps_the_paste_and_stops_the_pass() {
    for failure in [
        Failure::AgentRefused,
        Failure::AfterClaim,
        Failure::Withdrawn,
        Failure::AfterBodyRead,
        Failure::BodyUnavailable,
        Failure::BodyReadWithWritableLog,
        Failure::Claim,
    ] {
        Box::pin(check_failure(failure)).await;
    }
}

async fn check_failure(failure: Failure) {
    let probe = Arc::new(WithdrawSender {
        failure,
        gate: OnceLock::new(),
    });
    let rig = Rig::open_with_steps(probe.clone()).await;
    let shared = workspace(1);
    let session = rig.add_session("failed", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let body = two_kib_body(1);
    let (id, result) = stage(&rig, &driver(person(2), &shared), &session, &body).await;
    assert!(matches!(result, CommandEnding::Queued { .. }));
    let blob = waiting_body(&rig, &session).await;
    let next = enqueue(&rig, &session, "next").await;
    assert!(probe.gate.set(rig.gate.clone()).is_ok());
    if failure == Failure::Withdrawn {
        rig.gate.advance_person_revision(&person(2), 2);
    }
    if failure == Failure::BodyUnavailable {
        alter_log(
            &rig,
            "ALTER TABLE session_body_blobs RENAME TO inaccessible_bodies",
        )
        .await;
    }
    if failure == Failure::BodyReadWithWritableLog {
        // Only the read needs full_bytes. Saving an ending and releasing the
        // blob both remain possible, so neither failure can mask a lost paste.
        alter_log(
            &rig,
            "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO hidden_size",
        )
        .await;
    }
    if failure == Failure::AgentRefused {
        rig.agent
            .set_placement(Placement::Refuse(CommandRefusalCode::ContentUnsupported));
    }
    let authority_changed = matches!(
        failure,
        Failure::AfterClaim | Failure::AfterBodyRead | Failure::Withdrawn
    );
    if authority_changed {
        alter_log(&rig, FAIL_PAUSE).await;
    } else if failure == Failure::Claim {
        alter_log(&rig, FAIL_CLAIM).await;
    } else if failure != Failure::BodyReadWithWritableLog {
        alter_log(
            &rig,
            "CREATE TRIGGER refuse_ending BEFORE UPDATE ON session_command_receipts
            WHEN NEW.receipt_state IN ('refused', 'failedBeforeEffect', 'paused')
            BEGIN SELECT RAISE(ABORT, 'ending refused'); END;",
        )
        .await;
    }
    let head = rig.newest(&session).await;
    rig.end_turn(&session).await;
    if failure == Failure::BodyReadWithWritableLog {
        assert_eq!(
            rig.newest(&session).await,
            head,
            "a read failure must save nothing"
        );
        alter_log(
            &rig,
            "ALTER TABLE session_body_blobs RENAME COLUMN hidden_size TO full_bytes",
        )
        .await;
    }
    if failure == Failure::BodyUnavailable {
        alter_log(
            &rig,
            "ALTER TABLE inaccessible_bodies RENAME TO session_body_blobs",
        )
        .await;
    }
    let claimed = matches!(failure, Failure::AfterClaim | Failure::AgentRefused);
    let before = rig.waiting(&session).await;
    assert_eq!(before, rig.rebuilt(&session).await);
    assert_eq!(
        before.iter().any(|entry| entry.request_id == id),
        !claimed,
        "{failure:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&next), 0, "{failure:?}");
    assert_eq!(
        rig.agent.prompt_calls_for(&id),
        usize::from(failure == Failure::AgentRefused)
    );
    assert_eq!(
        rig.writer
            .read_body_blob(&session.key, &blob, 0, None)
            .await
            .expect("body"),
        BodyBlobRead::Bytes {
            total_bytes: 2048,
            bytes: body.as_bytes().to_vec()
        },
        "{failure:?}"
    );
    let receipt = rig
        .writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("receipt")
        .expect("saved");
    assert_eq!(
        receipt.state,
        if claimed {
            CommandReceiptState::Claimed
        } else {
            CommandReceiptState::Queued
        }
    );
    if authority_changed {
        alter_log(&rig, REPAIR_PAUSE).await;
    } else if failure == Failure::Claim {
        alter_log(&rig, REPAIR_CLAIM).await;
    } else if failure != Failure::BodyReadWithWritableLog {
        alter_log(&rig, "DROP TRIGGER refuse_ending").await;
    }
    if matches!(
        failure,
        Failure::BodyUnavailable | Failure::BodyReadWithWritableLog
    ) {
        for _ in 0..2_000 {
            rig.clock
                .advance(switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL)
                .expect("advance");
            tokio::task::yield_now().await;
            if !rig.writer.recording_health(&session.key).is_behind() {
                break;
            }
        }
        assert!(!rig.writer.recording_health(&session.key).is_behind());
    }
    rig.agent.set_placement(Placement::Place);
    rig.service.dispatch_waiting(&session.key).await;
    rig.service.dispatch_waiting(&session.key).await;
    let delivered = matches!(
        failure,
        Failure::Claim | Failure::BodyUnavailable | Failure::BodyReadWithWritableLog
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&id),
        usize::from(delivered || failure == Failure::AgentRefused),
        "{failure:?}"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&next),
        usize::from(failure == Failure::AgentRefused),
        "{failure:?}"
    );
    if delivered {
        assert_eq!(rig.agent.prompt_for(&id).expect("prompt").text, body);
    } else if !claimed {
        assert_eq!(
            rig.writer
                .receipt(&session.key, id.as_str())
                .await
                .expect("receipt")
                .expect("saved")
                .refusal,
            None
        );
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting.len(), 2);
        assert!(waiting.iter().all(|e| e.state == WaitingState::Paused));
        assert_eq!(
            rig.writer
                .read_body_blob(&session.key, &blob, 0, None)
                .await
                .expect("retained"),
            BodyBlobRead::Bytes {
                total_bytes: 2048,
                bytes: body.into_bytes()
            }
        );
    }
}

#[tokio::test]
async fn mismatched_paste_hash_preserves_the_preview_and_reference_and_runs_the_next_prompt() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("mismatch", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let (id, result) = stage(
        &rig,
        &driver(person(2), &shared),
        &session,
        &two_kib_body(1),
    )
    .await;
    assert!(matches!(result, CommandEnding::Queued { .. }));
    let blob = waiting_body(&rig, &session).await;
    let original = rig.waiting(&session).await.remove(0);
    let next = enqueue(&rig, &session, "next").await;
    alter_log(
        &rig,
        "UPDATE session_body_blobs SET body = zeroblob(full_bytes)",
    )
    .await;
    let head = rig.newest(&session).await;

    rig.end_turn(&session).await;

    let receipt = rig
        .writer
        .receipt(&session.key, id.as_str())
        .await
        .expect("read")
        .expect("receipt");
    assert_eq!(receipt.state, CommandReceiptState::Paused);
    assert_eq!(receipt.refusal, None);
    assert_eq!(receipt.latest_event_number, head + 1);
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert_eq!(rig.agent.prompt_calls_for(&next), 1);
    let held = rig.waiting(&session).await;
    assert_eq!(held, rig.rebuilt(&session).await);
    assert_eq!(
        held[0].hold_reason,
        Some(switchboard_session_payloads::WaitingReason::TextDamaged)
    );
    assert_eq!(held[0].prompt, original.prompt);
    let rig = rig.restart().await;
    let answer = issue(
        &rig,
        &session,
        CommandAction::PullBackQueued {
            target_request_id: id,
            expected_version: version(held[0].version),
        },
    )
    .await;
    let [switchboard_session_log::AdmittedPart::ByReference { preview, body_ref }] =
        original.prompt.parts.as_slice()
    else {
        panic!("reference")
    };
    assert_eq!(body_ref.blob_id, blob);
    assert!(
        matches!(answer, CommandEnding::QueueChanged {change:switchboard_session_calls::QueueChange::PulledBack {parts},..} if parts == [switchboard_session_calls::PulledBackPart::ByReference { preview:preview.clone(),body_ref:body_ref.clone() }])
    );
    assert!(
        matches!(rig.writer.read_body_blob(&session.key,&blob,0,None).await.unwrap(),BodyBlobRead::Bytes{bytes,..} if bytes==vec![0;2048])
    );
}

#[tokio::test]
async fn immediate_paste_read_failure_still_reports_a_recorded_refusal() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("immediate", Some(&shared)).await;
    alter_log(
        &rig,
        "CREATE TRIGGER unreadable_paste AFTER INSERT ON session_body_blobs
        BEGIN UPDATE session_body_blobs SET body = NULL WHERE blob_id = NEW.blob_id; END;",
    )
    .await;

    let (id, result) = stage(
        &rig,
        &driver(person(2), &shared),
        &session,
        &two_kib_body(1),
    )
    .await;

    assert!(
        matches!(
            result,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RecordingBehind,
                event_number: Some(_),
                ..
            }
        ),
        "{result:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(rig.waiting(&session).await.is_empty());
}

#[tokio::test]
async fn failed_stop_pause_is_retried_before_any_automatic_start() {
    for read_fails in [true, false] {
        let rig = Rig::open().await;
        let session = rig.add_session("park", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let first = enqueue(&rig, &session, "first").await;
        let second = enqueue(&rig, &session, "second").await;
        stop(&rig, &session).await;
        alter_log(
            &rig,
            if read_fails {
                "ALTER TABLE session_waiting_prompts RENAME TO inaccessible_queue"
            } else {
                FAIL_PAUSE
            },
        )
        .await;
        let ended = rig.end_turn(&session).await;
        rig.service.turn_ended(&session.key, &ended).await;
        assert_eq!(rig.agent.prompt_calls_for(&first), 0);
        alter_log(
            &rig,
            if read_fails {
                "ALTER TABLE inaccessible_queue RENAME TO session_waiting_prompts"
            } else {
                REPAIR_PAUSE
            },
        )
        .await;
        rig.service.turn_ended(&session.key, &ended).await;
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting.len(), 2);
        assert!(
            waiting
                .iter()
                .all(|entry| entry.state == WaitingState::Paused)
        );
        assert_eq!(waiting, rig.rebuilt(&session).await);
        assert!(matches!(
            issue(
                &rig,
                &session,
                CommandAction::SendQueuedNow {
                    target_request_id: second.clone(),
                    expected_version: version(2),
                }
            )
            .await,
            CommandEnding::QueueChanged { .. }
        ));
        assert_eq!(rig.agent.prompt_calls_for(&second), 1);
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&first), 0);
        assert!(matches!(
            issue(&rig, &session, CommandAction::ResumeQueue).await,
            CommandEnding::QueueChanged { .. }
        ));
        assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    }
}

#[tokio::test]
async fn unavailable_authority_never_writes_a_pause() {
    let rig = Rig::open().await;
    let session = rig.add_session("authority", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "keep").await;
    rig.gate.authority_lost();
    alter_log(&rig, FAIL_PAUSE).await;
    rig.end_turn(&session).await;
    alter_log(&rig, REPAIR_PAUSE).await;
    crate::support::authority_feed::sync(
        &rig.feed,
        crate::support::authority_feed::snapshot(
            switchboard_session_ports::test_support::fixture_feed_epoch(),
        ),
    );
    rig.service.dispatch_waiting(&session.key).await;
    let commands = crate::support::command_rig::saved_commands(&rig.path, "authority").await;
    assert!(!commands.iter().any(|event| matches!(
        event,
        switchboard_session_log::CommandEvent::QueuePaused { .. }
    )));
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
}

#[tokio::test]
async fn explicit_actions_resolve_an_unsaved_stop_pause_without_releasing_neighbours() {
    for send_now in [false, true] {
        let rig = Rig::open().await;
        let session = rig.add_session("explicit", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let first = enqueue(&rig, &session, "first").await;
        let second = enqueue(&rig, &session, "second").await;
        stop(&rig, &session).await;
        alter_log(&rig, FAIL_PAUSE).await;
        rig.end_turn(&session).await;
        alter_log(&rig, REPAIR_PAUSE).await;
        let action = if send_now {
            CommandAction::SendQueuedNow {
                target_request_id: second.clone(),
                expected_version: version(1),
            }
        } else {
            CommandAction::ResumeQueue
        };
        let result = issue(&rig, &session, action).await;
        assert!(
            matches!(result, CommandEnding::QueueChanged { .. }),
            "{result:?}"
        );
        assert_eq!(rig.agent.prompt_calls_for(&first), usize::from(!send_now));
        assert_eq!(rig.agent.prompt_calls_for(&second), usize::from(send_now));
        rig.end_turn(&session).await;
        assert_eq!(rig.agent.prompt_calls_for(&second), 1);
        assert_eq!(rig.agent.prompt_calls_for(&first), usize::from(!send_now));
        let remaining = rig.waiting(&session).await;
        assert_eq!(remaining, rig.rebuilt(&session).await);
        if send_now {
            assert!(
                matches!(remaining.as_slice(), [e] if e.request_id == first && e.state == WaitingState::Paused)
            );
        } else {
            assert!(remaining.is_empty());
        }
    }
}

#[tokio::test]
async fn unsaved_claim_rechecks_the_original_sender_after_reconnect() {
    let rig = Rig::open().await;
    let session = rig.add_session("fenced", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let id = enqueue(&rig, &session, "original feed").await;
    alter_log(&rig, FAIL_CLAIM).await;
    rig.end_turn(&session).await;
    assert_eq!(rig.waiting(&session).await.len(), 1);
    alter_log(&rig, REPAIR_CLAIM).await;
    rig.gate.authority_ready(
        "019abcde-f001-7a23-8b45-6789abcdef45"
            .parse()
            .expect("new epoch"),
    );
    rig.service.dispatch_waiting(&session.key).await;
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
    assert_eq!(
        rig.writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("receipt")
            .expect("saved")
            .refusal,
        None
    );
    assert!(rig.waiting(&session).await.is_empty());
}
