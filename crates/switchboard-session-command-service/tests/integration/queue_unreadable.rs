//! One unreadable index row or event must not prevent delivery of its neighbours.
use super::{enqueue, issue};
use crate::support::command_rig::{
    Rig, TestSession, driver, person, queue, turn, version, workspace,
};
use sqlx::{Connection, SqliteConnection};
use switchboard_session_calls::{
    CommandAction, CommandEnding, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_payloads::CommandRefusalCode;
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug)]
enum Damage {
    Body,
    Order,
}

async fn damage(rig: &Rig, id: &RequestId, damage: Damage) -> usize {
    let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("open log");
    let sql = match damage {
        Damage::Body => "UPDATE session_events SET body = 'broken' WHERE request_id = ?",
        Damage::Order => "UPDATE session_waiting_prompts SET queue_order = -1 WHERE request_id = ?",
    };
    assert_eq!(
        sqlx::query(sql)
            .bind(id.as_str())
            .execute(&mut db)
            .await
            .expect("damage one row")
            .rows_affected(),
        1
    );
    let size: i64 = sqlx::query_scalar(
        "SELECT length(CAST(body AS BLOB)) FROM session_events WHERE request_id = ?",
    )
    .bind(id.as_str())
    .fetch_one(&mut db)
    .await
    .expect("size");
    db.close().await.expect("close");
    usize::try_from(size).expect("size")
}

async fn reject_changes(rig: &Rig, session: &TestSession, id: &RequestId) {
    for action in [
        CommandAction::SendQueuedNow {
            target_request_id: id.clone(),
            expected_version: version(1),
        },
        CommandAction::DeleteQueued {
            target_request_id: id.clone(),
            expected_version: version(1),
        },
        CommandAction::PullBackQueued {
            target_request_id: id.clone(),
            expected_version: version(1),
        },
    ] {
        assert!(matches!(
            issue(rig, session, action).await,
            CommandEnding::Refused {
                reason: CommandRefusalCode::UnknownEntry,
                ..
            }
        ));
    }
}

#[tokio::test]
async fn a_damaged_entry_does_not_hide_the_two_good_ones() {
    for fault in [Damage::Body, Damage::Order] {
        for bad in 0..3 {
            Box::pin(check_neighbours(fault, bad)).await;
        }
    }
}

async fn check_neighbours(fault: Damage, bad: usize) {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("damaged", Some(&shared)).await;
    let other = rig.add_session("healthy", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let mut good = Vec::new();
    for text in ["one", "two", "six"] {
        good.push((enqueue(&rig, &session, text).await, text));
    }
    let (id, _) = good.remove(bad);
    let size = damage(&rig, &id, fault).await;
    let rows = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("partial list");
    assert_eq!(rows.unreadable_request_ids, [id.to_string()]);
    assert_eq!(rows.unreadable_bytes, size);
    let readable = rows.entries;
    assert_eq!(
        readable.iter().map(|e| &e.request_id).collect::<Vec<_>>(),
        good.iter().map(|(id, _)| id).collect::<Vec<_>>()
    );
    assert_eq!(
        rig.writer.total_waiting_bytes().await.expect("total"),
        size + 6
    );
    reject_changes(&rig, &session, &id).await;
    let sender = driver(person(1), &shared);
    assert!(matches!(
        rig.outcome(&sender, &session, &id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Queued,
            ..
        }
    ));
    good.push((enqueue(&rig, &session, "more").await, "more"));
    let elsewhere = enqueue(&rig, &other, "elsewhere").await;
    rig.agent.end_turn();
    let rig = Box::pin(rig.restart()).await;
    assert!(matches!(
        rig.outcome(&sender, &session, &id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Paused,
            ..
        }
    ));
    assert!(matches!(
        issue(&rig, &session, CommandAction::ResumeQueue).await,
        CommandEnding::QueueChanged { .. }
    ));
    for (expected, text) in &good {
        assert_eq!(rig.agent.prompt_calls_for(expected), 1);
        assert_eq!(
            rig.agent.prompt_for(expected).expect("delivered").text,
            *text
        );
        rig.end_turn(&session).await;
    }
    assert_eq!(rig.agent.prompt_calls_for(&id), 0);
    assert!(
        good.iter()
            .all(|(request, _)| rig.agent.prompt_calls_for(request) == 1)
    );
    assert!(matches!(
        rig.outcome(&sender, &session, &id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Queued,
            ..
        }
    ));
    assert_eq!(rig.agent.prompt_calls_for(&elsewhere), 0);
    let rows = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("entry retained");
    assert_eq!(rows.unreadable_request_ids, [id.to_string()]);
    assert!(rows.entries.is_empty());
}

/// The person can neither run, delete nor take back the damaged entry, so nothing they do
/// could free a queue that waited for it.
#[tokio::test]
async fn a_new_prompt_starts_on_an_idle_session_beside_a_damaged_entry() {
    for fault in [Damage::Body, Damage::Order] {
        for paused in [false, true] {
            for restart in [false, true] {
                Box::pin(start_beside_damage(fault, paused, restart)).await;
            }
        }
    }
}

async fn start_beside_damage(fault: Damage, paused: bool, restart: bool) {
    let case = format!("{fault:?} paused={paused} restart={restart}");
    let mut rig = Rig::open().await;
    let session = rig.add_session("idle", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let bad = enqueue(&rig, &session, "bad").await;
    if paused {
        super::stop(&rig, &session).await;
        rig.end_turn(&session).await;
        damage(&rig, &bad, fault).await;
    } else {
        damage(&rig, &bad, fault).await;
        rig.end_turn(&session).await;
    }
    if restart {
        rig = Box::pin(rig.restart()).await;
    }
    assert_eq!(rig.agent.running(), None, "{case}");

    let first = rig.new_request_id();
    let sender = driver(person(1), &workspace(1));
    let answer = rig
        .ending(&sender, rig.command(&session, &first, queue("first")))
        .await;
    let second = enqueue(&rig, &session, "second").await;

    assert!(
        matches!(answer, CommandEnding::Started { .. }),
        "{case}: {answer:?}"
    );
    assert_eq!(rig.agent.prompt_for(&first).expect("started").text, "first");
    rig.end_turn(&session).await;
    assert_eq!(
        rig.agent.prompt_for(&second).expect("next in line").text,
        "second"
    );
    assert_eq!(rig.agent.prompt_calls_for(&bad), 0, "{case}");
    let rows = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("entry retained");
    assert_eq!(rows.unreadable_request_ids, [bad.to_string()], "{case}");
}

#[tokio::test]
async fn a_damaged_row_still_counts_towards_the_entry_cap() {
    let rig = Rig::open().await;
    let session = rig.add_session("full", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let bad = enqueue(&rig, &session, "bad").await;
    damage(&rig, &bad, Damage::Body).await;
    for _ in 1..32 {
        enqueue(&rig, &session, "waiting").await;
    }
    assert!(matches!(
        issue(&rig, &session, queue("one too many")).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::QueueFull,
            ..
        }
    ));
}

#[tokio::test]
async fn missing_event_counts_towards_the_cap_and_the_session_still_opens() {
    let rig = Rig::open().await;
    let session = rig.add_session("missing", Some(&workspace(1))).await;
    rig.agent.begin_turn(turn("busy"));
    let bad = enqueue(&rig, &session, "missing").await;
    for _ in 1..32 {
        enqueue(&rig, &session, "x").await;
    }
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&rig.path)
        .foreign_keys(false);
    let mut db = SqliteConnection::connect_with(&options)
        .await
        .expect("fixture");
    let removed = sqlx::query("DELETE FROM session_events WHERE request_id = ?")
        .bind(bad.as_str())
        .execute(&mut db)
        .await
        .expect("remove one event");
    assert_eq!(removed.rows_affected(), 1);
    db.close().await.expect("close");

    let answer = issue(&rig, &session, queue("33")).await;
    assert!(
        matches!(
            answer,
            CommandEnding::Refused {
                reason: CommandRefusalCode::QueueFull,
                ..
            }
        ),
        "{answer:?}"
    );
    let rows = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("partial queue");
    assert_eq!(rows.entry_count(), 32);
    assert_eq!(rows.entries.len(), 31);
    assert_eq!(rows.unreadable_request_ids, [bad.to_string()]);
    assert_eq!(rows.unreadable_bytes, 0);
    assert_eq!(rig.writer.total_waiting_bytes().await.expect("total"), 31);
    let capture = rig
        .writer
        .capture_position(&session.key)
        .await
        .expect("opens")
        .expect("session");
    assert_eq!(capture.waiting, rows.entries);
    assert_eq!(capture.unreadable_request_ids, rows.unreadable_request_ids);
}

#[tokio::test]
async fn refused_close_releases_only_the_two_readable_prompts() {
    use switchboard_session_command_service::ControlOutcome;
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("refused-close", Some(&shared)).await;
    rig.agent.begin_turn(turn("busy"));
    let first = enqueue(&rig, &session, "first").await;
    let bad = enqueue(&rig, &session, "bad").await;
    let last = enqueue(&rig, &session, "last").await;
    damage(&rig, &bad, Damage::Body).await;
    *rig.agent.daily.close.lock().expect("close") = Some(ControlOutcome::Refused(
        switchboard_session_payloads::CommandRefusalCode::PermissionWithdrawn,
    ));
    assert!(matches!(
        issue(&rig, &session, CommandAction::CloseSession).await,
        CommandEnding::Refused {
            reason: CommandRefusalCode::PermissionWithdrawn,
            ..
        }
    ));
    let sender = driver(person(1), &shared);
    assert!(matches!(
        rig.outcome(&sender, &session, &bad).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::Paused,
            ..
        }
    ));
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&first), 1);
    assert_eq!(rig.agent.prompt_calls_for(&last), 0);
    rig.end_turn(&session).await;
    assert_eq!(rig.agent.prompt_calls_for(&last), 1);
    assert_eq!(rig.agent.prompt_calls_for(&bad), 0);
}

#[tokio::test]
async fn close_parks_even_a_queue_with_only_one_unreadable_entry() {
    let rig = Rig::open().await;
    let session = rig.add_session("damaged-close", Some(&workspace(1))).await;
    let busy = turn("busy");
    rig.agent.begin_turn(busy.clone());
    let bad = enqueue(&rig, &session, "broken").await;
    damage(&rig, &bad, Damage::Body).await;
    assert!(matches!(
        issue(&rig, &session, CommandAction::CloseSession).await,
        CommandEnding::Closed { .. }
    ));
    let rows = rig
        .writer
        .waiting_prompts(&session.key)
        .await
        .expect("waiting");
    assert_eq!(rows.unreadable_request_ids, [bad.to_string()]);
    assert!(rows.has_paused && !rows.has_queued);
    let before = rig.newest(&session).await;
    rig.service.turn_ended(&session.key, &busy).await;
    assert_eq!(rig.newest(&session).await, before);
    assert_eq!(rig.agent.prompt_calls_for(&bad), 0);
}

#[tokio::test]
async fn archive_ends_both_neighbours_and_the_unreadable_entry() {
    for fault in [Damage::Body, Damage::Order] {
        let rig = Rig::open().await;
        let session = rig.add_session("archive", Some(&workspace(1))).await;
        rig.agent.begin_turn(turn("busy"));
        let first = enqueue(&rig, &session, "first").await;
        let bad = enqueue(&rig, &session, "bad").await;
        let last = enqueue(&rig, &session, "last").await;
        damage(&rig, &bad, fault).await;
        assert!(matches!(
            issue(&rig, &session, CommandAction::ArchiveSession).await,
            CommandEnding::Archived { .. }
        ));
        assert_eq!(
            rig.writer
                .waiting_prompts(&session.key)
                .await
                .expect("waiting")
                .entry_count(),
            0
        );
        for id in [first, bad, last] {
            let receipt = rig
                .writer
                .receipt(&session.key, id.as_str())
                .await
                .expect("read")
                .expect("receipt");
            assert_eq!(receipt.refusal, Some(CommandRefusalCode::SessionArchived));
            assert_eq!(rig.agent.prompt_calls_for(&id), 0);
        }
    }
}
