use std::sync::Arc;

use router_clock::{ManualClock, RuntimeClock};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey, SessionLogSessionInput};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FirstSeenAtMs, GroupPlace, Item, ItemBody, ItemOrder,
};
use tokio::sync::broadcast::error::TryRecvError;
use tokio_util::sync::CancellationToken;

use super::{LivePartKind, LiveTextAddition, LiveTextRefusal, SessionLiveChange};
use crate::SessionLogWriter;

struct Rig {
    writer: Arc<SessionLogWriter>,
    session: SessionLogKey,
    stop: CancellationToken,
    _folder: tempfile::TempDir,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn rig() -> Rig {
    let folder = tempfile::tempdir().expect("temp folder");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (writer, task) = SessionLogWriter::open(
        &folder
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        clock as Arc<dyn RuntimeClock>,
        crate::RecordingBudget::default(),
    )
    .await
    .expect("open writer");
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(task.run(stop.clone()));
    let session = SessionLogKey::new("live");
    writer
        .ensure_session(&SessionLogSessionInput {
            session_key: session.clone(),
            agent_kind: None,
            agent_session_id: None,
        })
        .await
        .expect("session");
    Rig {
        writer,
        session,
        stop,
        _folder: folder,
    }
}

fn reply(id: &str, place: u64, text: &str) -> Item {
    Item {
        id: id.parse().expect("item id"),
        turn: None,
        order: ItemOrder::from(place),
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        body: ItemBody::Assistant {
            group: GroupPlace {
                id: "group-1".parse().expect("group id"),
                order: ItemOrder::from(place),
            },
            body: AssistantBody::Message {
                text: BoundedText::whole(text),
            },
        },
    }
}

impl Rig {
    async fn save(&self, payload: SessionLogEventPayload) -> u64 {
        self.writer
            .commit_events(
                self.session.clone(),
                None,
                vec![self.writer.new_event(payload)],
            )
            .await
            .expect("saved")
            .durable_end()
            .expect("one event")
    }

    fn addition(&self, id: &str, revision: u32, from: u32, text: &str) -> LiveTextAddition {
        LiveTextAddition {
            item_id: id.parse().expect("item id"),
            part_id: "text".parse().expect("part id"),
            part_revision: revision,
            from_byte: from,
            text: text.to_owned(),
        }
    }

    fn begin(&self, id: &str, revision: u32) -> Result<(), LiveTextRefusal> {
        let (item_id, part_id) = part_of(id);
        self.writer.begin_live_part(
            &self.session,
            &item_id,
            &part_id,
            LivePartKind::Text,
            revision,
        )
    }
}

/// The item and its one text part.
fn part_of(
    id: &str,
) -> (
    switchboard_session_payloads::ItemId,
    switchboard_session_payloads::PartId,
) {
    (
        id.parse().expect("item id"),
        "text".parse().expect("part id"),
    )
}

fn saved_number(change: &SessionLiveChange) -> Option<u64> {
    match change {
        SessionLiveChange::Saved(event) => Some(event.event_number),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_join_racing_forced_saves_sees_every_saved_event_exactly_once() {
    let rig = Arc::new(rig().await);
    const SAVES: u64 = 60;
    let saver = {
        let rig = Arc::clone(&rig);
        tokio::spawn(async move {
            for index in 0..SAVES {
                rig.save(SessionLogEventPayload::ItemFinished {
                    item: reply(&format!("item-{index}"), index + 1, "done"),
                })
                .await;
            }
        })
    };
    let mut joins = Vec::new();
    for _ in 0..12 {
        joins.push(
            rig.writer
                .capture_head_and_subscribe(&rig.session)
                .await
                .expect("join")
                .expect("session"),
        );
        tokio::task::yield_now().await;
    }
    saver.await.expect("saver");

    let held = rig
        .writer
        .live
        .joins_holding_store
        .lock()
        .expect("probe")
        .clone();
    assert!(
        held.len() == 12 && held.iter().all(|held| *held),
        "every join holds the store from its head to its subscribe, so no save falls between: {held:?}"
    );
    for mut cut in joins {
        let mut seen: Vec<u64> = (1..=cut.durable_head).collect();
        loop {
            match cut.changes.try_recv() {
                Ok(change) => seen.extend(saved_number(&change)),
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                Err(TryRecvError::Lagged(missed)) => panic!("lagged by {missed}"),
            }
        }
        assert_eq!(
            seen,
            (1..=SAVES).collect::<Vec<_>>(),
            "the head and the stream together hold each saved event once, in order (head {})",
            cut.durable_head
        );
    }
}

#[tokio::test]
async fn text_of_an_item_whose_opening_event_is_not_saved_is_held_until_it_is() {
    let rig = rig().await;
    let mut cut = rig
        .writer
        .capture_head_and_subscribe(&rig.session)
        .await
        .expect("join")
        .expect("session");
    rig.begin("reply", 1).expect("part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "early "))
        .expect("held");
    assert!(
        matches!(cut.changes.try_recv(), Err(TryRecvError::Empty)),
        "no reader sees text before its item's opening event is saved"
    );

    let opened_at = rig
        .save(SessionLogEventPayload::ItemOpened {
            item: reply("reply", 1, ""),
        })
        .await;
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 6, "words"))
        .expect("visible");

    let changes: Vec<_> = std::iter::from_fn(|| cut.changes.try_recv().ok()).collect();
    assert_eq!(saved_number(&changes[0]), Some(opened_at));
    assert!(matches!(
        &changes[1],
        SessionLiveChange::PartRevision {
            part_revision: 1,
            ..
        }
    ));
    assert_eq!(
        changes[2],
        SessionLiveChange::TextAdded(rig.addition("reply", 1, 0, "early "))
    );
    assert_eq!(
        changes[3],
        SessionLiveChange::TextAdded(rig.addition("reply", 1, 6, "words"))
    );
}

#[tokio::test]
async fn text_held_before_any_reader_or_save_reaches_a_later_join_once() {
    let rig = rig().await;
    // Nothing has joined or saved yet: the session's live state has no history bound.
    rig.begin("reply", 1).expect("part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "early "))
        .expect("held");
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    let mut cut = rig
        .writer
        .capture_head_and_subscribe(&rig.session)
        .await
        .expect("join")
        .expect("session");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 6, "words"))
        .expect("the held part is still open");

    assert_eq!(cut.durable_head, 1);
    assert_eq!(
        cut.open_parts
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>(),
        vec!["early "],
        "the held prefix survives the first save and reaches the join once"
    );
    assert_eq!(
        cut.changes.try_recv().expect("addition"),
        SessionLiveChange::TextAdded(rig.addition("reply", 1, 6, "words"))
    );
    assert!(matches!(cut.changes.try_recv(), Err(TryRecvError::Empty)));

    // A real replacement still starts the live state over.
    rig.writer
        .replace_history(&rig.session, false)
        .await
        .expect("replace");
    let after = rig
        .writer
        .capture_head_and_subscribe(&rig.session)
        .await
        .expect("join")
        .expect("session");
    assert!(
        after.open_parts.is_empty(),
        "a replaced history keeps none of the old one's parts"
    );
}

#[tokio::test]
async fn a_join_mid_part_gets_the_text_so_far_and_only_later_additions() {
    let rig = rig().await;
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    rig.begin("reply", 1).expect("part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "so far"))
        .expect("text");
    let mut cut = rig
        .writer
        .capture_head_and_subscribe(&rig.session)
        .await
        .expect("join")
        .expect("session");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 6, " and more"))
        .expect("text");

    assert_eq!(cut.durable_head, 1);
    assert_eq!(cut.open_parts.len(), 1);
    assert_eq!(cut.open_parts[0].text, "so far");
    assert_eq!(
        cut.changes.try_recv().expect("addition"),
        SessionLiveChange::TextAdded(rig.addition("reply", 1, 6, " and more"))
    );
    assert!(matches!(cut.changes.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn finished_stale_and_misplaced_text_is_refused() {
    let rig = rig().await;
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    rig.begin("reply", 2).expect("part");
    assert_eq!(rig.begin("reply", 2), Err(LiveTextRefusal::StaleRevision));
    assert_eq!(
        rig.writer
            .append_live_text(&rig.session, rig.addition("reply", 1, 0, "old")),
        Err(LiveTextRefusal::StaleRevision)
    );
    assert_eq!(
        rig.writer
            .append_live_text(&rig.session, rig.addition("reply", 2, 3, "gap")),
        Err(LiveTextRefusal::OffsetMismatch)
    );
    rig.save(SessionLogEventPayload::ItemFinished {
        item: reply("reply", 1, "final"),
    })
    .await;
    assert_eq!(
        rig.writer
            .append_live_text(&rig.session, rig.addition("reply", 2, 0, "late")),
        Err(LiveTextRefusal::ItemFinished)
    );
    assert_eq!(rig.begin("reply", 3), Err(LiveTextRefusal::ItemFinished));
}

#[tokio::test]
async fn replacing_the_history_tells_joined_readers_to_start_again() {
    let rig = rig().await;
    rig.save(SessionLogEventPayload::ItemFinished {
        item: reply("reply", 1, "final"),
    })
    .await;
    let mut cut = rig
        .writer
        .capture_head_and_subscribe(&rig.session)
        .await
        .expect("join")
        .expect("session");
    let replaced = rig
        .writer
        .replace_history(&rig.session, false)
        .await
        .expect("replace");

    assert_ne!(replaced, cut.history_id);
    assert_eq!(
        cut.changes.try_recv().expect("change"),
        SessionLiveChange::HistoryReplaced {
            history_id: replaced
        }
    );
}

#[tokio::test]
async fn held_text_reaches_the_journal_only_after_open_and_stops_at_close() {
    let rig = rig().await;
    let drafts = rig
        .writer
        .attach_draft_journal(crate::DraftLayoutRollout::ReplaceOnly);
    for (id, interrupted) in [("finished", false), ("interrupted", true)] {
        let (item_id, _) = part_of(id);
        rig.begin(id, 3).expect("held part");
        rig.writer
            .append_live_text(&rig.session, rig.addition(id, 3, 0, "held"))
            .expect("held");
        assert_eq!(drafts.save_due().await, crate::DraftTickReport::default());

        rig.save(SessionLogEventPayload::ItemOpened {
            item: reply(id, 1, ""),
        })
        .await;
        assert_eq!(drafts.save_due().await.saved.len(), 1);
        let saved = rig
            .writer
            .draft_texts(&rig.session, &item_id)
            .await
            .expect("journal");
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].attempt, saved[0].text.as_str()), (3, "held"));
        rig.writer
            .append_live_text(&rig.session, rig.addition(id, 3, 4, " pending"))
            .expect("dirty");
        let item = reply(id, 1, "final");
        rig.save(if interrupted {
            SessionLogEventPayload::ItemInterrupted { item }
        } else {
            SessionLogEventPayload::ItemFinished { item }
        })
        .await;
        assert_eq!(
            drafts.save_due().await,
            crate::DraftTickReport::default(),
            "no stale save or refusal"
        );
        assert!(
            rig.writer
                .draft_texts(&rig.session, &item_id)
                .await
                .expect("clean")
                .is_empty()
        );
    }
}

#[tokio::test]
async fn a_replaced_history_forgets_pending_text_before_the_next_tick() {
    let rig = rig().await;
    let drafts = rig
        .writer
        .attach_draft_journal(crate::DraftLayoutRollout::ReplaceOnly);
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    rig.begin("reply", 1).expect("part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "old"))
        .expect("dirty");
    rig.writer
        .replace_history(&rig.session, false)
        .await
        .expect("replace");
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    assert_eq!(
        drafts.save_due().await,
        crate::DraftTickReport::default(),
        "not even a stale attempt"
    );
    let (item_id, _) = part_of("reply");
    assert!(
        rig.writer
            .draft_texts(&rig.session, &item_id)
            .await
            .expect("new history")
            .is_empty()
    );
    rig.begin("reply", 1).expect("fresh part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "new"))
        .expect("new");
    assert_eq!(drafts.save_due().await.saved.len(), 1);
    assert_eq!(
        rig.writer
            .draft_texts(&rig.session, &item_id)
            .await
            .expect("saved")[0]
            .text,
        "new"
    );
}

#[tokio::test]
async fn the_attached_journal_is_shared_but_does_not_keep_the_writer_alive_after_shutdown() {
    let folder = tempfile::tempdir().expect("folder");
    let (writer, task) = SessionLogWriter::open(
        &folder.path().join("log.sqlite"),
        Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        crate::RecordingBudget::default(),
    )
    .await
    .expect("writer");
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    let running = tokio::spawn(task.run(stop.clone()));
    let drafts = writer.attach_draft_journal(crate::DraftLayoutRollout::ReplaceOnly);
    assert!(Arc::ptr_eq(
        &drafts,
        &writer.attach_draft_journal(crate::DraftLayoutRollout::ReplaceThenAppend)
    ));
    let old = Arc::downgrade(&drafts);
    drop(drafts);
    assert!(old.upgrade().is_none());
    let fresh = writer.attach_draft_journal(crate::DraftLayoutRollout::ReplaceThenAppend);
    assert!(!old.ptr_eq(&Arc::downgrade(&fresh)));
    drop(fresh);
    stop.cancel();
    running.await.expect("stopped");
    assert_eq!(Arc::strong_count(&writer), 1);
    assert_eq!(Arc::strong_count(&writer.store), 1);
    let released = Arc::downgrade(&writer);
    writer.close_when_last().await.expect("SQLite close");
    assert!(released.upgrade().is_none());
}

#[tokio::test]
async fn only_the_first_chunk_carries_the_whole_prefix_to_the_journal() {
    let rig = rig().await;
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    rig.begin("reply", 1).expect("part");
    let mut actions = Vec::new();
    let mut drafts = super::DraftChanges {
        session: &rig.session,
        actions: &mut actions,
        current_gen: Some(1),
    };
    let mut sessions = rig.writer.live.sessions();
    let live = sessions.get_mut(&rig.session).expect("live");
    for offset in 0..128 {
        live.append_text(rig.addition("reply", 1, offset, "x"), &mut drafts)
            .expect("append");
    }
    drop(sessions);
    let changes = actions;
    assert_eq!(changes.len(), 128);
    let full_notes = changes
        .iter()
        .filter(|action| matches!(action, super::DraftSyncAction::Note { .. }))
        .count();
    assert_eq!(full_notes, 1, "a growing prefix per chunk is quadratic");
    for (offset, action) in changes.iter().enumerate().skip(1) {
        assert!(
            matches!(action,super::DraftSyncAction::Append{from_byte,delta,..} if *from_byte==offset && delta=="x")
        );
    }
}

#[tokio::test]
async fn the_next_append_restores_a_forgotten_journal_part_before_the_next_save() {
    let rig = rig().await;
    rig.save(SessionLogEventPayload::ItemOpened {
        item: reply("reply", 1, ""),
    })
    .await;
    let drafts = rig
        .writer
        .attach_draft_journal(crate::DraftLayoutRollout::ReplaceThenAppend);
    let (id, _) = part_of("reply");
    rig.begin("reply", 1).expect("part");
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 0, "prefix"))
        .expect("first chunk");
    drafts.forget_item(&rig.session, &id);
    rig.writer
        .append_live_text(&rig.session, rig.addition("reply", 1, 6, " suffix"))
        .expect("next chunk");
    assert_eq!(drafts.save_due().await.saved.len(), 1);
    let saved = rig
        .writer
        .draft_texts(&rig.session, &id)
        .await
        .expect("journal");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].text, "prefix suffix");
}
