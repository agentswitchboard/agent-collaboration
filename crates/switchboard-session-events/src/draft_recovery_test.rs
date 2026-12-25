//! Retry and receipt recovery through the running journal and the real log.
use std::sync::atomic::Ordering;

use router_clock::RuntimeClock;
use switchboard_session_log::SessionLogEventPayload;
use tokio::sync::broadcast::error::TryRecvError;

use super::{DRAFT_SAVE_TICK, RunningJournal, expected_window, note, reply};
use crate::{LivePartKind, LiveTextAddition, SessionLiveChange, SessionLogCommitFailure};

#[tokio::test]
async fn repeated_draft_failures_back_off_to_five_seconds_and_success_resets_the_window() {
    let mut journal = RunningJournal::open().await;
    note(&journal.drafts, &journal.rig, "reply", 1, "first");
    journal.drive().await;

    for failures in 0..9 {
        let delay = expected_window(failures);
        assert!(
            journal
                .rig
                .clock
                .has_not_due_check_now(journal.rig.clock.monotonic_now().after(delay))
        );
        journal.fail_one_window(delay).await;
        assert_eq!(journal.rig.saved_text("reply").await, None);
    }
    let attempts = journal.groups();
    note(&journal.drafts, &journal.rig, "reply", 1, "latest");
    journal
        .advance(std::time::Duration::from_millis(4999))
        .await;
    assert_eq!(journal.groups(), attempts);
    journal.advance(std::time::Duration::from_millis(1)).await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "latest".into()))
    );

    note(&journal.drafts, &journal.rig, "reply", 1, "latest!");
    journal.drive().await;
    journal.advance(DRAFT_SAVE_TICK).await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 2, "latest!".into()))
    );
    journal.assert_idle().await;
}

#[tokio::test]
async fn finish_cancels_a_backed_off_retry_and_a_late_refusal_does_not_change_the_delay() {
    let mut journal = RunningJournal::open().await;
    note(&journal.drafts, &journal.rig, "reply", 1, "draft");
    journal.drive().await;
    for failures in 0..3 {
        journal.fail_one_window(expected_window(failures)).await;
    }
    let delay = expected_window(3);
    assert!(
        journal
            .rig
            .clock
            .has_not_due_check_now(journal.rig.clock.monotonic_now().after(delay))
    );

    journal
        .rig
        .save(SessionLogEventPayload::ItemFinished {
            item: reply("reply", "done"),
        })
        .await;
    journal.drive().await;
    journal.assert_idle().await;

    // The store refuses a late edit of the finished item. Only a confirmed
    // draft save can establish that draft inserts work again.
    note(&journal.drafts, &journal.rig, "reply", 1, "late");
    journal.drive().await;
    let attempts = journal.groups();
    journal.advance(delay).await;
    assert_eq!(journal.groups(), attempts + 1);
    assert_eq!(journal.rig.saved_text("reply").await, None);
    journal.assert_idle().await;

    journal.rig.open_reply("next").await;
    note(&journal.drafts, &journal.rig, "next", 1, "next draft");
    journal.drive().await;
    assert!(
        journal
            .rig
            .clock
            .has_not_due_check_now(journal.rig.clock.monotonic_now().after(delay))
    );
    journal.advance(delay).await;
    assert_eq!(
        journal.rig.saved_text("next").await,
        Some((1, 1, "next draft".into()))
    );
}

#[tokio::test]
async fn lost_finish_answer_publishes_once_and_cancels_the_pending_draft_on_lookup() {
    let mut journal = RunningJournal::open().await;
    let writer = journal.rig.writer.clone();
    let session = journal.rig.session.clone();
    let id = journal.rig.key("reply").item_id;
    let part = "text".parse().expect("part");
    writer
        .begin_live_part(&session, &id, &part, LivePartKind::Text, 1)
        .expect("begin");
    let append = |from_byte, text: &str| {
        writer
            .append_live_text(
                &session,
                LiveTextAddition {
                    item_id: id.clone(),
                    part_id: part.clone(),
                    part_revision: 1,
                    from_byte,
                    text: text.into(),
                },
            )
            .expect("accepted live text");
    };
    append(0, "draft");
    journal.drive().await;
    journal.advance(DRAFT_SAVE_TICK).await;
    assert_eq!(
        journal.rig.saved_text("reply").await,
        Some((1, 1, "draft".into()))
    );
    append(5, " finished");
    journal.drive().await;
    let mut before = writer
        .capture_head_and_subscribe(&session)
        .await
        .expect("join")
        .expect("log");
    assert_eq!(
        before.open_parts.first().expect("open").text,
        "draft finished"
    );

    journal.rig.lose_answer.store(true, Ordering::SeqCst);
    let finish = writer.new_event(SessionLogEventPayload::ItemFinished {
        item: reply("reply", "draft finished"),
    });
    let result = writer
        .commit_events(session.clone(), None, vec![finish.clone()])
        .await;
    assert!(matches!(result, Err(SessionLogCommitFailure::NotSaved(_))));
    assert!(!journal.rig.lose_answer.load(Ordering::SeqCst));
    assert_eq!(before.changes.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(journal.rig.saved_text("reply").await, None);
    journal.drive().await;
    assert_eq!(journal.rig.clock.active_waits().len(), 1);

    let events = [finish];
    let receipt = writer
        .lookup_commit(&session, &events)
        .await
        .expect("lookup")
        .expect("saved");
    assert_eq!(receipt.durable_end(), Some(before.durable_head + 1));
    let saved = writer
        .events_after(&before.history_id, before.durable_head, 2)
        .await
        .expect("history");
    let [only] = saved.as_slice() else {
        panic!("expected one finish: {saved:?}")
    };
    assert_eq!(only.event_id, events[0].event_id);
    assert_eq!(only.record.payload, events[0].payload);
    assert_eq!(
        before.changes.try_recv(),
        Ok(SessionLiveChange::Saved(Box::new(only.clone())))
    );
    assert_eq!(
        before.changes.try_recv(),
        Ok(SessionLiveChange::PartClosed {
            item_id: id,
            part_id: part
        })
    );
    assert_eq!(
        writer
            .lookup_commit(&session, &events)
            .await
            .expect("repeat lookup"),
        Some(receipt)
    );
    assert_eq!(before.changes.try_recv(), Err(TryRecvError::Empty));
    journal.drive().await;
    journal.assert_idle().await;
    assert_eq!(journal.rig.saved_text("reply").await, None);
}
