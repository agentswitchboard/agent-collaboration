//! R66, R67, D37: the queue is explicit, saved and first in first out; changes name the entry and
//! its version; delete wins only before the claim; after a stop the waiting prompts park until
//! someone sends, and "send now" releases only the entry it names.

use switchboard_session_calls::{
    CommandAction, CommandEnding, QueueChange, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_command_service::CommandLimits;
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode;
use workspace_ids::RequestId;

use crate::support::command_rig::{
    Rig, TestSession, driver, interrupt, person, pulled_back_text, queue, turn, version, workspace,
};
use crate::support::made_up_agent::Placement;

async fn running_session(rig: &Rig, name: &str) -> TestSession {
    let session = rig.add_session(name, Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("turn-running"));
    session
}

async fn queue_one(rig: &Rig, session: &TestSession, words: &str) -> RequestId {
    let id = rig.new_request_id();
    let answer = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(session, &id, queue(words)),
        )
        .await;
    assert!(matches!(answer, CommandEnding::Queued { .. }), "{answer:?}");
    id
}

fn change(target: &RequestId, entry_version: u32, kind: &str) -> CommandAction {
    let target_request_id = target.clone();
    let expected_version = version(entry_version);
    match kind {
        "delete" => CommandAction::DeleteQueued {
            target_request_id,
            expected_version,
        },
        "pull" => CommandAction::PullBackQueued {
            target_request_id,
            expected_version,
        },
        _ => CommandAction::SendQueuedNow {
            target_request_id,
            expected_version,
        },
    }
}

fn started_request(rig: &Rig) -> Vec<RequestId> {
    rig.agent
        .calls()
        .iter()
        .filter_map(|call| call.prompt_request().cloned())
        .collect()
}

#[tokio::test]
async fn a_prompt_queued_on_an_idle_session_with_nothing_waiting_starts_at_once() {
    let rig = Rig::open().await;
    let session = rig.add_session("idle-queue", Some(&workspace(1))).await;
    let id = rig.new_request_id();

    let answer = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(&session, &id, queue("now")),
        )
        .await;

    assert!(
        matches!(answer, CommandEnding::Started { .. }),
        "{answer:?}"
    );
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
}

#[tokio::test]
async fn waiting_prompts_run_first_in_first_out_as_ordinary_turns_end() {
    let rig = Rig::open().await;
    let session = running_session(&rig, "fifo").await;
    let first = queue_one(&rig, &session, "first").await;
    let second = queue_one(&rig, &session, "second").await;
    assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);

    rig.end_turn(&session).await;
    let after_one = started_request(&rig);
    rig.end_turn(&session).await;

    assert_eq!(after_one, vec![first.clone()]);
    assert_eq!(started_request(&rig), vec![first, second]);
    assert!(rig.waiting(&session).await.is_empty());
}

#[tokio::test]
async fn a_full_queue_refuses_the_next_prompt_and_records_it() {
    let rig = Rig::open_with(CommandLimits {
        max_waiting_entries: 2,
        ..CommandLimits::default()
    })
    .await;
    let session = running_session(&rig, "full").await;
    queue_one(&rig, &session, "a").await;
    queue_one(&rig, &session, "b").await;

    let third = rig
        .ending(
            &driver(person(1), &workspace(1)),
            rig.command(&session, &rig.new_request_id(), queue("c")),
        )
        .await;

    assert!(
        matches!(
            third,
            CommandEnding::Refused {
                reason: CommandRefusalCode::QueueFull,
                event_number: Some(_),
                ..
            }
        ),
        "{third:?}"
    );
    assert_eq!(rig.waiting(&session).await.len(), 2);
}

#[tokio::test]
async fn delete_wins_before_claim_and_requires_the_new_version_after_a_lost_answer() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = running_session(&rig, "delete").await;
    let deleted = queue_one(&rig, &session, "deleted").await;
    let lost = queue_one(&rig, &session, "lost").await;
    let placed = queue_one(&rig, &session, "placed").await;
    let delete_request = rig.command(
        &session,
        &rig.new_request_id(),
        change(&deleted, 1, "delete"),
    );

    let before_claim = rig.ending(&sender, delete_request.clone()).await;
    let repeated = rig.ending(&sender, delete_request).await;
    rig.agent.set_placement(Placement::Lost);
    rig.end_turn(&session).await;
    rig.agent.set_placement(Placement::Place);
    rig.end_turn(&session).await;
    let after_claim = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), change(&lost, 1, "delete")),
        )
        .await;
    let after_place = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                change(&placed, 1, "delete"),
            ),
        )
        .await;

    assert!(
        matches!(
            before_claim,
            CommandEnding::QueueChanged {
                change: QueueChange::Deleted,
                ..
            }
        ),
        "{before_claim:?}"
    );
    assert_eq!(
        repeated, before_claim,
        "the same delete twice gets the same answer"
    );
    assert!(matches!(
        rig.outcome(&sender, &session, &deleted).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Cancelled,
            ..
        }
    ));
    assert!(matches!(
        after_claim,
        CommandEnding::Refused {
            reason: switchboard_session_payloads::CommandRefusalCode::VersionMismatch,
            ..
        }
    ));
    assert!(
        matches!(&rig.waiting(&session).await[..], [entry] if entry.request_id==lost && entry.version>1 && entry.hold_reason==Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent))
    );
    assert_eq!(
        after_place,
        CommandEnding::AlreadyPlaced {
            target_request_id: placed
        }
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&deleted),
        0,
        "a deleted prompt never runs"
    );
}

#[tokio::test]
async fn pull_back_returns_the_parts_and_a_stale_version_changes_nothing() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = running_session(&rig, "pull").await;
    let target = queue_one(&rig, &session, "back to the composer").await;

    let stale = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), change(&target, 2, "send")),
        )
        .await;
    let waiting_after_stale = rig.waiting(&session).await;
    let pull_request = rig.command(&session, &rig.new_request_id(), change(&target, 1, "pull"));
    let pulled = rig.ending(&sender, pull_request.clone()).await;
    // R60: a repeat gets the first answer, the same parts, though the entry has left the list.
    let repeated = rig.ending(&sender, pull_request).await;

    assert!(
        matches!(
            stale,
            CommandEnding::Refused {
                reason: CommandRefusalCode::VersionMismatch,
                ..
            }
        ),
        "{stale:?}"
    );
    assert_eq!(waiting_after_stale.len(), 1, "the queue is unchanged");
    assert!(
        matches!(
            &pulled,
            CommandEnding::QueueChanged { change: QueueChange::PulledBack { parts }, .. }
                if *parts == pulled_back_text("back to the composer")
        ),
        "{pulled:?}"
    );
    assert_eq!(repeated, pulled, "the repeat gets the same parts back");
    assert!(rig.waiting(&session).await.is_empty());
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn after_a_stop_the_queue_parks_and_send_now_releases_only_the_named_entry() {
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = running_session(&rig, "parked").await;
    let first = queue_one(&rig, &session, "first").await;
    let second = queue_one(&rig, &session, "second").await;
    let third = queue_one(&rig, &session, "third").await;
    let stopped = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                interrupt(&turn("turn-running")),
            ),
        )
        .await;
    assert!(
        matches!(stopped, CommandEnding::StopRequested { .. }),
        "{stopped:?}"
    );

    rig.end_turn(&session).await;
    let parked = rig.waiting(&session).await;
    let second_version = parked
        .iter()
        .find(|entry| entry.request_id == second)
        .expect("second waits")
        .version;
    let released = rig
        .ending(
            &sender,
            rig.command(
                &session,
                &rig.new_request_id(),
                change(&second, second_version, "send"),
            ),
        )
        .await;
    let after_release = rig.waiting(&session).await;

    assert!(
        parked
            .iter()
            .all(|entry| entry.state == WaitingState::Paused),
        "{parked:?}"
    );
    assert!(
        matches!(
            released,
            CommandEnding::QueueChanged {
                change: QueueChange::Released,
                ..
            }
        ),
        "{released:?}"
    );
    assert_eq!(started_request(&rig), vec![second]);
    assert_eq!(
        after_release
            .iter()
            .map(|entry| (entry.request_id.clone(), entry.state))
            .collect::<Vec<_>>(),
        vec![
            (first.clone(), WaitingState::Paused),
            (third, WaitingState::Paused)
        ],
        "the rest stay parked"
    );
    assert_eq!(after_release, rig.rebuilt(&session).await);
    rig.end_turn(&session).await;
    assert_eq!(
        rig.agent.prompt_calls_for(&first),
        0,
        "parked until someone sends"
    );
    let resumed = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), CommandAction::ResumeQueue),
        )
        .await;
    assert!(
        matches!(
            resumed,
            CommandEnding::QueueChanged {
                change: QueueChange::Resumed,
                ..
            }
        ),
        "{resumed:?}"
    );
    assert_eq!(
        rig.agent.prompt_calls_for(&first),
        1,
        "resume runs the first"
    );
}

#[tokio::test]
async fn a_refused_close_restores_only_the_entry_released_from_a_paused_queue() {
    use switchboard_session_command_service::ControlOutcome;
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = running_session(&rig, "mixed").await;
    let first = queue_one(&rig, &session, "parked").await;
    let second = queue_one(&rig, &session, "released").await;
    let stop = rig.command(
        &session,
        &rig.new_request_id(),
        interrupt(&turn("turn-running")),
    );
    assert!(matches!(
        rig.ending(&sender, stop).await,
        CommandEnding::StopRequested { .. }
    ));
    rig.end_turn(&session).await;
    let parked = rig.waiting(&session).await;
    assert_eq!(parked.len(), 2);
    assert!(
        parked
            .iter()
            .all(|entry| entry.state == WaitingState::Paused)
    );
    rig.agent.begin_turn(turn("busy"));
    let release = rig.command(
        &session,
        &rig.new_request_id(),
        change(&second, parked[1].version, "send"),
    );
    assert!(matches!(
        rig.ending(&sender, release).await,
        CommandEnding::QueueChanged {
            change: QueueChange::Released,
            ..
        }
    ));
    let states = |entries: Vec<switchboard_session_log::WaitingEntry>| {
        entries
            .into_iter()
            .map(|entry| (entry.request_id, entry.state))
            .collect::<Vec<_>>()
    };
    let expected = vec![
        (first, WaitingState::Paused),
        (second, WaitingState::Queued),
    ];
    assert_eq!(states(rig.waiting(&session).await), expected);
    *rig.agent.daily.close.lock().expect("close") = Some(ControlOutcome::Refused(
        switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
    ));
    let close = rig.command(&session, &rig.new_request_id(), CommandAction::CloseSession);
    assert!(matches!(
        rig.ending(&sender, close).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::PermissionWithdrawn,
            ..
        }
    ));
    assert_eq!(states(rig.waiting(&session).await), expected);
    assert_eq!(states(rig.rebuilt(&session).await), expected);
    assert!(started_request(&rig).is_empty());
}

#[tokio::test]
async fn thirty_two_unsendable_prompts_fill_the_queue_until_one_is_explicitly_retried() {
    use switchboard_session_payloads::WaitingReason;
    let rig = Rig::open().await;
    let session = running_session(&rig, "full-held").await;
    let mut ids = Vec::new();
    for index in 0..32 {
        ids.push(queue_one(&rig, &session, &format!("kept {index}")).await);
    }
    rig.agent
        .set_placement(Placement::Refuse(CommandRefusalCode::ContentUnsupported));
    rig.end_turn(&session).await;
    let entries = rig.waiting(&session).await;
    assert_eq!(entries, rig.rebuilt(&session).await);
    assert_eq!(entries.len(), 32);
    assert!(
        entries
            .iter()
            .all(|e| e.hold_reason == Some(WaitingReason::ContentUnsupported))
    );
    let sender = driver(person(1), &workspace(1));
    let request = rig.command(&session, &rig.new_request_id(), queue("thirty-third"));
    assert!(matches!(
        rig.ending(&sender, request).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::QueueFull,
            ..
        }
    ));
    assert_eq!(rig.waiting(&session).await, entries);
    rig.agent.set_placement(Placement::Place);
    let request = rig.command(
        &session,
        &rig.new_request_id(),
        change(&ids[7], entries[7].version, "send"),
    );
    assert!(matches!(
        rig.ending(&sender, request).await,
        CommandEnding::QueueChanged {
            change: QueueChange::Released,
            ..
        }
    ));
    assert_eq!(rig.agent.prompt_calls_for(&ids[7]), 2);
    rig.end_turn(&session).await;
    assert_eq!(rig.waiting(&session).await.len(), 31);
    for (at, id) in ids.iter().enumerate() {
        assert_eq!(rig.agent.prompt_calls_for(id), if at == 7 { 2 } else { 1 });
    }
}

#[tokio::test]
async fn recovered_claims_above_capacity_remain_accessible_until_taken_back_or_deleted() {
    use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
    use switchboard_session_payloads::WaitingReason;
    let rig = Rig::open().await;
    let session = running_session(&rig, "overflow").await;
    let mut ids = Vec::new();
    // Earlier writers reused the vacated place while the claim remained uncertain.
    for index in 0..34 {
        let id = queue_one(&rig, &session, &format!("keep {index}")).await;
        if index < 2 {
            let claim = rig.writer.new_command_event(
                id.as_str(),
                SessionLogEventPayload::Command {
                    command: CommandEvent::Claimed {
                        turn_id: None,
                        admission_id: format!("admitted-{index}"),
                    },
                },
            );
            rig.writer
                .commit_events(session.key.clone(), None, vec![claim])
                .await
                .expect("claim");
        }
        ids.push(id);
    }
    rig.agent.end_turn();
    let rig = rig.restart().await;
    let sender = driver(person(1), &workspace(1));
    for (removed, action) in ["pull", "delete"].into_iter().enumerate() {
        let current = rig.waiting(&session).await;
        assert_eq!(current.len(), 34 - removed);
        assert_eq!(current, rig.rebuilt(&session).await);
        let cut = rig
            .writer
            .capture_position(&session.key)
            .await
            .expect("read")
            .expect("log");
        assert_eq!(cut.waiting.len(), 32);
        assert_eq!(cut.unreadable_request_ids.len(), 2 - removed);
        let first = cut.waiting.first().expect("recovered claim");
        assert_eq!(first.request_id, ids[removed]);
        assert_eq!(first.hold_reason, Some(WaitingReason::MayHaveBeenSent));
        let request = rig.command(&session, &rig.new_request_id(), queue("over capacity"));
        assert!(matches!(
            rig.ending(&sender, request).await,
            CommandEnding::Refused {
                reason: CommandRefusalCode::QueueFull,
                ..
            }
        ));
        let request = rig.command(
            &session,
            &rig.new_request_id(),
            change(&first.request_id, first.version, action),
        );
        let result = rig.ending(&sender, request).await;
        if removed == 0 {
            assert!(
                matches!(result, CommandEnding::QueueChanged{change:QueueChange::PulledBack{parts},..} if matches!(parts.as_slice(),[switchboard_session_calls::PulledBackPart::Text{text}] if text=="keep 0"))
            );
        } else {
            assert!(matches!(
                result,
                CommandEnding::QueueChanged {
                    change: QueueChange::Deleted,
                    ..
                }
            ));
        }
    }
    let cut = rig
        .writer
        .capture_position(&session.key)
        .await
        .expect("read")
        .expect("log");
    assert!(cut.unreadable_request_ids.is_empty());
    assert_eq!(
        cut.waiting
            .iter()
            .map(|e| e.request_id.clone())
            .collect::<Vec<_>>(),
        ids[2..]
    );
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn repeated_pull_back_refuses_an_unreadable_original_queue_event() {
    use sqlx::Connection;
    let rig = Rig::open().await;
    let sender = driver(person(1), &workspace(1));
    let session = running_session(&rig, "damaged-pull").await;
    let target = queue_one(&rig, &session, "keep this text").await;
    let request = rig.command(&session, &rig.new_request_id(), change(&target, 1, "pull"));
    assert!(
        matches!(rig.ending(&sender,request.clone()).await,CommandEnding::QueueChanged{change:QueueChange::PulledBack{parts},..} if !parts.is_empty())
    );
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(rig.folder().path().join("session-log.sqlite"));
    let mut db = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let changed = sqlx::query("UPDATE session_events SET body = X'FF' WHERE request_id = ?")
        .bind(target.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    assert!(changed.rows_affected() > 0);
    assert!(matches!(
        rig.ending(&sender, request).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::RecordingBehind,
            event_number: None,
            ..
        }
    ));
}
