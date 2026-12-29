//! One damaged row costs its own session one save or its next turn. Every other session keeps
//! saving, keeps its turns and is never asked to wait for it (T-0076, T-0077). Trouble with the
//! file still holds everyone.

use crate::damaged_rows_stand::{
    LogFile, LogLines, RunningWriter, input, saved_turns, submit, turn_started,
};
use sqlx::Connection;
use switchboard_session_events::{
    DraftSaveFailure, NewTurnAdmission, RecordingBehind, RecordingBehindReason, RecordingBudget,
    SessionLogCommitFailure, SessionLogWriter,
};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, BodyBlobInput, CommandEvent, CommandReceipt, DraftLayout,
    DraftPart, DraftRowInput, ItemCut, PlaceWindow, PromptVerb, QueuedAuthority, ReceiptAction,
    SessionLogEventPayload, SessionLogKey, SessionLogStore, SessionRegistrationBinding,
    WaitingState,
};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder, SessionBody,
};

const GOOD: &str = "a-good";
const BAD: &str = "m-bad";
const LAST: &str = "z-good";
const NOT_SAVED: SessionLogCommitFailure =
    SessionLogCommitFailure::NotSaved(RecordingBehindReason::Damaged);

fn reply(id: &str, place: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item"),
        turn: Some("turn-1".parse().expect("turn")),
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("time"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group"),
                order: ItemOrder::from(place),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

/// Each session holds one started turn and one open item before anything is damaged.
async fn seeded() -> LogFile {
    let file = LogFile::new();
    let (writer, task) = file.started().await;
    let running = RunningWriter::spawn(task);
    for session in [GOOD, BAD, LAST] {
        writer
            .commit_events(
                SessionLogKey::new(session),
                Some(input(session)),
                vec![
                    turn_started(&writer, "turn-1"),
                    writer.new_event(SessionLogEventPayload::ItemOpened {
                        item: reply("item-1", 1, "begun"),
                    }),
                ],
            )
            .await
            .expect("seed");
    }
    running.finish(writer).await;
    file
}

/// Fails every write of `BAD`'s turn "turn-2", after its event row is already in the save.
const REFUSE_TURN: &str = "CREATE TRIGGER refuse BEFORE INSERT ON session_turns \
    WHEN NEW.history_id = $H AND NEW.turn_id = 'turn-2' \
    BEGIN SELECT RAISE(ABORT, 'refused by the fixture'); END";

#[tokio::test]
async fn one_failing_save_in_a_group_leaves_nothing_behind_and_the_others_are_saved_once() {
    for damage in [
        "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
        "UPDATE session_histories SET newest_event_number = -1 WHERE history_id = $H",
        "UPDATE session_histories SET newest_event_number = 1 WHERE history_id = $H",
        "UPDATE session_turns SET turn_state = 'dreaming', turn_id = 'turn-2' WHERE history_id = $H",
        REFUSE_TURN,
    ] {
        let file = seeded().await;
        // The start sees a healthy file; the row goes bad while the Router runs.
        let (writer, task) = file.started().await;
        file.damage(BAD, damage).await;
        let events = file.count("SELECT COUNT(*) FROM session_events").await;

        let good = submit(&writer, GOOD, "turn-2");
        let bad = submit(&writer, BAD, "turn-2");
        let last = submit(&writer, LAST, "turn-2");
        let fresh = submit(&writer, "fresh", "turn-1");
        let running = RunningWriter::spawn(task);

        assert_eq!(bad.await.expect("answered"), Err(NOT_SAVED), "{damage}");
        // Turn, item, and at the start the interrupted item and turn come first.
        for (answer, end) in [(good, 5), (last, 5), (fresh, 1)] {
            let saved = answer.await.expect("answered").expect("saved");
            assert_eq!(saved.durable_end(), Some(end), "{damage}");
        }
        assert_eq!(
            file.count("SELECT COUNT(*) FROM session_events").await,
            events + 3,
            "{damage}: the failed save left an event, or another was saved twice"
        );
        for session in [GOOD, LAST, "fresh"] {
            assert_eq!(
                writer.admit_new_turn(&SessionLogKey::new(session)),
                NewTurnAdmission::Admitted,
                "{damage}"
            );
        }
        // The writer is still there for the next save of anyone.
        let next = submit(&writer, GOOD, "turn-3").await.expect("answered");
        assert_eq!(next.expect("saved").durable_end(), Some(6), "{damage}");
        assert_eq!(
            saved_turns(&writer, GOOD).await,
            [
                (1, "turn-1".to_owned()),
                (5, "turn-2".to_owned()),
                (6, "turn-3".to_owned())
            ]
        );
        running.finish(writer).await;
    }
}

#[tokio::test]
async fn a_first_save_that_fails_takes_its_header_and_its_registration_with_it() {
    let file = seeded().await;
    let (writer, task) = file.started().await;
    let mut raw = file.raw().await;
    sqlx::raw_sql(
        "CREATE TRIGGER refuse_first BEFORE INSERT ON session_turns \
           WHEN NEW.turn_id = 'refused' BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_binding BEFORE UPDATE OF central_session_id ON session_headers \
           WHEN NEW.session_key = 'm-bad' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .execute(&mut raw)
    .await
    .expect("triggers");
    raw.close().await.expect("close");
    let binding = || SessionRegistrationBinding {
        central_session_id: "019f0000-0000-7000-8000-0000000000ee"
            .parse()
            .expect("central id"),
        workspace_id: None,
    };

    let good = submit(&writer, GOOD, "turn-2");
    // The header and the registration go in; then the first turn is refused.
    let first = writer
        .submit_events_with_registration(
            SessionLogKey::new("new"),
            Some(input("new")),
            Some(binding()),
            vec![turn_started(&writer, "refused")],
        )
        .expect("queued");
    // The registration is refused; the events after it must not stay.
    let unregistered = writer
        .submit_events_with_registration(
            SessionLogKey::new(BAD),
            Some(input(BAD)),
            Some(binding()),
            vec![turn_started(&writer, "turn-2")],
        )
        .expect("queued");
    let running = RunningWriter::spawn(task);

    assert!(good.await.expect("answered").is_ok());
    assert_eq!(first.await.expect("answered"), Err(NOT_SAVED));
    assert_eq!(unregistered.await.expect("answered"), Err(NOT_SAVED));
    assert_eq!(
        file.count("SELECT COUNT(*) FROM session_headers WHERE session_key = 'new'")
            .await,
        0
    );
    assert_eq!(
        file.count("SELECT COUNT(*) FROM session_headers WHERE central_session_id IS NOT NULL")
            .await,
        0
    );
    assert_eq!(saved_turns(&writer, BAD).await, [(1, "turn-1".to_owned())]);
    running.finish(writer).await;
}

#[tokio::test]
async fn a_draft_that_cannot_be_saved_does_not_take_the_group_with_it() {
    let file = seeded().await;
    let (writer, task) = file.started().await;
    let mut drafts = Vec::new();
    for session in [GOOD, BAD] {
        // The start closed the earlier item, so each session opens another.
        let key = SessionLogKey::new(session);
        let opened = writer
            .submit_events(
                key.clone(),
                None,
                vec![writer.new_event(SessionLogEventPayload::ItemOpened {
                    item: reply("item-2", 2, ""),
                })],
            )
            .expect("queued");
        let history_id = writer
            .head(&key)
            .await
            .expect("head")
            .expect("session")
            .history_id;
        let draft = writer
            .submit_draft(
                DraftRowInput {
                    session_key: key,
                    history_id,
                    item_id: "item-2".parse().expect("item"),
                    part: DraftPart::Text,
                    attempt: 1,
                    revision: 1,
                    extends_revision: 0,
                    layout: DraftLayout::Replace,
                    text: "so far".to_owned(),
                    captured_at_ms: 1,
                },
                writer.clock().monotonic_now(),
            )
            .expect("queued");
        drafts.push((session, opened, draft));
    }
    file.damage(
        BAD,
        "CREATE TRIGGER refuse_draft BEFORE INSERT ON session_drafts WHEN NEW.history_id = $H \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .await;
    let running = RunningWriter::spawn(task);

    for (session, opened, draft) in drafts {
        assert!(opened.await.expect("answered").is_ok(), "{session}");
        let saved = draft.await.expect("answered").map(|_| ());
        let wanted = if session == BAD {
            Err(DraftSaveFailure::NotSaved(RecordingBehindReason::Damaged))
        } else {
            Ok(())
        };
        assert_eq!(saved, wanted, "{session}");
    }
    assert_eq!(file.count("SELECT COUNT(*) FROM session_drafts").await, 1);
    running.finish(writer).await;
}

#[tokio::test]
async fn trouble_with_the_file_holds_everyone_also_beside_a_bad_row() {
    for (full, reason) in [
        (false, RecordingBehindReason::Busy),
        (true, RecordingBehindReason::Full),
    ] {
        let file = seeded().await;
        let clock =
            std::sync::Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let mut store = SessionLogStore::open(&file.path).await.expect("open");
        if full {
            store.cap_file_pages(1).await.expect("cap");
        }
        let (writer, task) = SessionLogWriter::with_store(store, clock, RecordingBudget::default());
        writer.run_startup_recovery().await.expect("start");
        file.damage(
            BAD,
            "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
        )
        .await;
        let mut other = file.raw().await;
        if !full {
            sqlx::query("BEGIN IMMEDIATE")
                .execute(&mut other)
                .await
                .expect("hold the write lock");
        }

        let long = "x".repeat(200_000);
        let answers: Vec<_> = [GOOD, BAD, LAST]
            .into_iter()
            .map(|session| {
                let event = writer.new_event(SessionLogEventPayload::ItemFinished {
                    item: reply("long", 2, &long),
                });
                let answer = writer
                    .submit_events(SessionLogKey::new(session), None, vec![event])
                    .expect("queued");
                (session, answer)
            })
            .collect();
        let running = RunningWriter::spawn(task);

        for (session, answer) in answers {
            let answer = answer.await.expect("answered");
            if session == BAD {
                assert!(answer.is_err(), "{session}: {answer:?}");
            } else {
                assert_eq!(
                    answer,
                    Err(SessionLogCommitFailure::NotSaved(reason)),
                    "{session}"
                );
            }
        }
        for session in [GOOD, BAD, LAST, "never-seen"] {
            assert_eq!(
                writer.admit_new_turn(&SessionLogKey::new(session)),
                NewTurnAdmission::RefusedWhileBehind(reason),
                "{session}"
            );
        }
        if !full {
            sqlx::query("ROLLBACK")
                .execute(&mut other)
                .await
                .expect("release the lock");
            // One good save shows the file is free again. The bad row then stands alone.
            assert!(
                submit(&writer, GOOD, "turn-2")
                    .await
                    .expect("answer")
                    .is_ok()
            );
            assert_eq!(
                submit(&writer, BAD, "turn-2").await.expect("answer"),
                Err(NOT_SAVED)
            );
            for session in [GOOD, LAST] {
                assert_eq!(
                    writer.admit_new_turn(&SessionLogKey::new(session)),
                    NewTurnAdmission::Admitted
                );
            }
        }
        other.close().await.expect("close");
        running.finish(writer).await;
    }
}

#[tokio::test]
async fn a_body_that_cannot_be_kept_or_released_touches_no_other_session() {
    let file = seeded().await;
    let (writer, task) = file.started().await;
    let running = RunningWriter::spawn(task);
    let body = |blob: &str| BodyBlobInput {
        blob_id: blob.parse().expect("blob"),
        session_key: SessionLogKey::new(BAD),
        request_id: "019f0000-0000-7000-8000-000000000001".to_owned(),
        sha256_hex: "a".repeat(64).parse().expect("digest"),
        media_type: "text/plain".to_owned(),
        name: "paste.txt".to_owned(),
        is_text: true,
        body: b"pasted".to_vec(),
    };
    let kept = body("019f0000-0000-7000-8000-0000000000dd");
    writer.write_body_blob(&kept).await.expect("first body");
    file.damage(
        BAD,
        "CREATE TRIGGER refuse_body BEFORE INSERT ON session_body_blobs \
           BEGIN SELECT RAISE(ABORT, 'refused'); END; \
         CREATE TRIGGER refuse_release BEFORE UPDATE ON session_body_blobs \
           BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    )
    .await;

    let refused = body("019f0000-0000-7000-8000-0000000000de");
    assert_eq!(writer.write_body_blob(&refused).await, Err(NOT_SAVED));
    assert_eq!(
        writer.release_body_blob(&kept.blob_id).await,
        Err(NOT_SAVED)
    );
    for session in [GOOD, BAD, LAST] {
        assert_eq!(
            writer.admit_new_turn(&SessionLogKey::new(session)),
            NewTurnAdmission::Admitted,
            "{session}"
        );
        assert!(
            submit(&writer, session, "turn-2")
                .await
                .expect("answer")
                .is_ok()
        );
    }
    running.finish(writer).await;
}

fn queued() -> CommandEvent {
    let sender = "019f0000-0000-7000-8000-0000000000aa";
    CommandEvent::Queued {
        receipt: CommandReceipt {
            sender: sender.parse().expect("sender"),
            content_sha256: "a".repeat(64).parse().expect("digest"),
            action: ReceiptAction::Prompt {
                prompt: AdmittedPrompt {
                    verb: PromptVerb::Queue,
                    parts: vec![AdmittedPart::Text {
                        text: "PRIVATE words".to_owned(),
                    }],
                    model: None,
                    mode: None,
                    display_alias: None,
                    sender_sequence: None,
                    expires_at_ms: u64::MAX,
                },
            },
        },
        queue_order: 1,
        state: WaitingState::Queued,
        waiting_reason: None,
        authority: QueuedAuthority {
            person_id: sender.parse().expect("sender"),
            ticket: None,
            workspaces: Vec::new(),
        },
    }
}

/// Both faults in one filled log. The start leaves an unreadable item and a queue it cannot
/// pause, says so once by id, and holds only the unpaused session. Saves then meet a bad row in
/// a group, and the reader shows the item's notice.
#[tokio::test]
async fn a_filled_log_with_both_faults_starts_holds_one_session_and_saves_the_rest() {
    const UNPAUSED: &str = "unpaused";
    let file = seeded().await;
    let (writer, task) = file.open().await;
    writer.run_startup_recovery().await.expect("start");
    let running = RunningWriter::spawn(task);
    for (session, request) in [
        (UNPAUSED, "019f0000-0000-7000-8000-000000000001"),
        (LAST, "019f0000-0000-7000-8000-000000000002"),
    ] {
        let event = writer.new_command_event(
            request,
            SessionLogEventPayload::Command { command: queued() },
        );
        writer
            .commit_events(
                SessionLogKey::new(session),
                Some(input(session)),
                vec![event],
            )
            .await
            .expect("queued prompt");
    }
    writer
        .commit_events(
            SessionLogKey::new(BAD),
            None,
            vec![writer.new_event(SessionLogEventPayload::ItemOpened {
                item: reply("item-2", 2, "PRIVATE reply"),
            })],
        )
        .await
        .expect("open item");
    running.finish(writer).await;
    file.damage(
        BAD,
        "UPDATE session_events SET encoding = 'PRIVATE-encoding' \
         WHERE history_id = $H AND item_id = 'item-2'",
    )
    .await;
    file.damage(
        UNPAUSED,
        "CREATE TRIGGER refuse_pause BEFORE UPDATE ON session_waiting_prompts \
         WHEN OLD.session_log_id = $S BEGIN SELECT RAISE(ABORT, 'PRIVATE'); END",
    )
    .await;

    let lines = LogLines::default();
    let _capture = tracing::subscriber::set_default(lines.clone());
    let mut starts = Vec::new();
    for _start in 0..2 {
        let (writer, _task) = file.started().await;
        starts.push(lines.take());
        writer
            .close_log(&tokio_util::sync::CancellationToken::new())
            .await
            .expect("close");
    }
    let (writer, task) = file.started().await;
    let running = RunningWriter::spawn(task);

    let [first, second] = starts.as_slice() else {
        panic!("two starts")
    };
    assert_eq!(first, second, "each start names the same rows once");
    let [item, header] = first.as_slice() else {
        panic!("one line for each row: {first:?}")
    };
    assert!(
        item.starts_with("WARN") && item.contains(BAD) && item.contains("session_items"),
        "{item}"
    );
    assert!(
        header.contains(UNPAUSED) && header.contains("session_headers"),
        "{header}"
    );
    assert!(
        first.iter().all(|line| !line.contains("PRIVATE")),
        "{first:?}"
    );

    let unpaused = SessionLogKey::new(UNPAUSED);
    let held = NewTurnAdmission::RefusedWhileBehind(RecordingBehindReason::Damaged);
    assert_eq!(writer.admit_new_turn(&unpaused), held);
    // No time belongs to it: nothing that is counted from a moment would end it.
    assert_eq!(
        writer.recording_behind(&unpaused),
        Some(RecordingBehind {
            reason: RecordingBehindReason::Damaged,
            behind_for: None,
        })
    );
    // Its saves still work, and none of them ends the hold: the prompt is still not paused.
    assert!(
        submit(&writer, UNPAUSED, "turn-9")
            .await
            .expect("answer")
            .is_ok()
    );
    assert_eq!(writer.admit_new_turn(&unpaused), held);
    assert_eq!(
        file.count("SELECT COUNT(*) FROM session_waiting_prompts WHERE paused = 0")
            .await,
        1,
        "the neighbour's prompt is paused"
    );
    for session in [GOOD, BAD, LAST] {
        assert_eq!(
            writer.admit_new_turn(&SessionLogKey::new(session)),
            NewTurnAdmission::Admitted,
            "{session}"
        );
    }

    file.damage(
        GOOD,
        "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = $H",
    )
    .await;
    assert_eq!(
        submit(&writer, GOOD, "turn-2").await.expect("answer"),
        Err(NOT_SAVED)
    );
    assert!(
        submit(&writer, LAST, "turn-2")
            .await
            .expect("answer")
            .is_ok()
    );

    let head = writer
        .head(&SessionLogKey::new(BAD))
        .await
        .expect("head")
        .expect("session");
    let cut = ItemCut {
        event_number: head.newest_event_number,
        last_item_place: head.last_item_place,
    };
    let page = writer
        .items_as_of(
            &head.history_id,
            cut,
            PlaceWindow::Newer { after: 0, limit: 9 },
        )
        .await
        .expect("page");
    let [first_item, notice] = page.as_slice() else {
        panic!("{page:?}")
    };
    assert_eq!(first_item.item, reply("item-1", 1, "begun"));
    assert!(
        matches!(&notice.item.body, ItemBody::Session { body: SessionBody::Notice { text } }
            if text == "This part could not be read."),
        "{notice:?}"
    );
    running.finish(writer).await;
}
