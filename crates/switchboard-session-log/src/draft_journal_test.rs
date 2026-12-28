use hegel::{TestCase, generators as gs};
use switchboard_session_payloads::{AssistantBody, DecimalCount, ItemBody};

use crate::{
    DraftBounds, DraftLayout, DraftPart, DraftRefusal, DraftRowInput, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogHistoryId, SessionLogKey, SessionLogMemberOutcome,
    SessionLogStore, fold_draft_rows,
    session_log_test_support::{
        AT_MS, assistant_message, command_event, event, queued_command, save_commands,
        store_with_session,
    },
};

/// The draft journal of item-1 in one history of one session.
struct Journal {
    key: SessionLogKey,
    history_id: SessionLogHistoryId,
}

fn draft(
    journal: &Journal,
    attempt: u32,
    revision: u64,
    layout: DraftLayout,
    text: &str,
) -> DraftRowInput {
    DraftRowInput {
        session_key: journal.key.clone(),
        history_id: journal.history_id.clone(),
        item_id: "item-1".parse().expect("item id"),
        part: DraftPart::Text,
        attempt,
        revision,
        extends_revision: revision.saturating_sub(1),
        layout,
        text: text.to_owned(),
        captured_at_ms: AT_MS,
    }
}

/// Opens item-1 in the session's current history and returns that history's journal.
async fn open_item(store: &mut SessionLogStore, key: &SessionLogKey) -> Journal {
    let opened = event(
        store,
        SessionLogEventPayload::ItemOpened {
            item: assistant_message("item-1", 1, ""),
        },
    );
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![opened],
            }],
            AT_MS,
        )
        .await
        .expect("open item");
    let Some(SessionLogMemberOutcome::EventsSaved { history_id, .. }) = outcomes.first() else {
        panic!("the item opened: {outcomes:?}");
    };
    Journal {
        key: key.clone(),
        history_id: history_id.clone(),
    }
}

async fn save(store: &mut SessionLogStore, input: DraftRowInput) -> SessionLogMemberOutcome {
    store
        .commit_group(&[SessionLogGroupMember::Draft(input)], AT_MS)
        .await
        .expect("commit")
        .pop()
        .expect("one outcome")
}

async fn text_so_far(store: &mut SessionLogStore, key: &SessionLogKey) -> String {
    store
        .draft_texts(key, "item-1")
        .await
        .expect("drafts")
        .pop()
        .map(|draft| draft.text)
        .unwrap_or_default()
}

#[tokio::test]
async fn a_replace_between_appends_keeps_only_the_replaced_text_and_what_follows() {
    let (_folder, mut store, key) = store_with_session("replace-append").await;
    let journal = open_item(&mut store, &key).await;

    for (revision, layout, text) in [
        (1, DraftLayout::Replace, "abc"),
        (2, DraftLayout::Append, "def"),
        (3, DraftLayout::Replace, "é"),
        (4, DraftLayout::Append, "!"),
    ] {
        let outcome = save(&mut store, draft(&journal, 1, revision, layout, text)).await;
        assert!(
            matches!(outcome, SessionLogMemberOutcome::DraftSaved(_)),
            "{outcome:?}"
        );
    }

    assert_eq!(text_so_far(&mut store, &key).await, "é!");
    assert_eq!(
        fold_draft_rows([
            (DraftLayout::Append, "abc"),
            (DraftLayout::Append, "def"),
            (DraftLayout::Append, "é"),
            (DraftLayout::Append, "!"),
        ]),
        "abcdefé!",
        "the wrong build that treats a Replace as an Append gives the concatenation"
    );
}

#[tokio::test]
async fn stale_duplicate_gap_wrong_base_and_old_attempt_rows_are_refused_and_change_nothing() {
    let (_folder, mut store, key) = store_with_session("refusals").await;
    let journal = open_item(&mut store, &key).await;
    save(
        &mut store,
        draft(&journal, 2, 1, DraftLayout::Replace, "first"),
    )
    .await;
    save(
        &mut store,
        draft(&journal, 2, 2, DraftLayout::Append, " second"),
    )
    .await;

    let stale = save(
        &mut store,
        draft(&journal, 2, 1, DraftLayout::Replace, "old"),
    )
    .await;
    let duplicate = save(
        &mut store,
        draft(&journal, 2, 2, DraftLayout::Append, " again"),
    )
    .await;
    let gap = save(
        &mut store,
        draft(&journal, 2, 4, DraftLayout::Append, " skipped"),
    )
    .await;
    let wrong_base = save(
        &mut store,
        DraftRowInput {
            extends_revision: 1,
            ..draft(&journal, 2, 3, DraftLayout::Append, " based on one")
        },
    )
    .await;
    let old_attempt = save(
        &mut store,
        draft(&journal, 1, 3, DraftLayout::Append, " old run"),
    )
    .await;

    assert_eq!(
        stale,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::Stale)
    );
    assert_eq!(
        duplicate,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::Duplicate)
    );
    assert_eq!(
        gap,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::Gap)
    );
    assert_eq!(
        wrong_base,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::WrongBase)
    );
    assert_eq!(
        old_attempt,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::OldAttempt)
    );
    assert_eq!(text_so_far(&mut store, &key).await, "first second");
}

#[tokio::test]
async fn a_delayed_draft_from_a_replaced_history_is_refused_even_when_item_and_revision_fit() {
    let (_folder, mut store, key) = store_with_session("replaced").await;
    let old = open_item(&mut store, &key).await;
    save(
        &mut store,
        draft(&old, 1, 1, DraftLayout::Replace, "old history"),
    )
    .await;
    store
        .replace_history(&key, false, AT_MS)
        .await
        .expect("replace history");
    // The new history opens an item with the same id, so a row starting at revision 1
    // would fit its empty journal.
    let new = open_item(&mut store, &key).await;

    let delayed = save(
        &mut store,
        draft(
            &old,
            1,
            1,
            DraftLayout::Replace,
            "delayed from the old history",
        ),
    )
    .await;
    let rows_after_refusal = text_so_far(&mut store, &key).await;
    let current = save(
        &mut store,
        draft(&new, 1, 1, DraftLayout::Replace, "new history"),
    )
    .await;

    assert_ne!(old.history_id, new.history_id);
    assert_eq!(
        delayed,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::ReplacedHistory)
    );
    assert_eq!(
        rows_after_refusal, "",
        "the new history's journal is untouched"
    );
    assert!(
        matches!(current, SessionLogMemberOutcome::DraftSaved(_)),
        "{current:?}"
    );
    assert_eq!(text_so_far(&mut store, &key).await, "new history");
}

#[tokio::test]
async fn a_draft_for_a_finished_item_is_refused_inside_the_save() {
    let (_folder, mut store, key) = store_with_session("finished").await;
    let journal = open_item(&mut store, &key).await;
    let finished = event(
        &store,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("item-1", 1, "done"),
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![finished],
            }],
            AT_MS,
        )
        .await
        .expect("finish");

    let late = save(
        &mut store,
        draft(&journal, 1, 1, DraftLayout::Replace, "late"),
    )
    .await;

    assert_eq!(
        late,
        SessionLogMemberOutcome::DraftRefused(DraftRefusal::ItemNotOpen)
    );
    assert_eq!(store.draft_row_count().await.expect("count"), 0);
}

#[tokio::test]
async fn appends_past_the_row_bound_are_retired_into_one_replace_in_the_same_save() {
    let (folder, store, key) = store_with_session("bounds").await;
    drop(store);
    let mut store = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
        .await
        .expect("reopen")
        .with_draft_bounds(DraftBounds {
            max_rows: 3,
            max_bytes: 1_000,
        });
    let journal = open_item(&mut store, &key).await;
    save(&mut store, draft(&journal, 1, 1, DraftLayout::Replace, "a")).await;
    save(&mut store, draft(&journal, 1, 2, DraftLayout::Append, "b")).await;
    save(&mut store, draft(&journal, 1, 3, DraftLayout::Append, "c")).await;

    let compacted = save(&mut store, draft(&journal, 1, 4, DraftLayout::Append, "d")).await;

    assert!(
        matches!(compacted, SessionLogMemberOutcome::DraftSaved(saved) if saved.saved_layout == DraftLayout::Replace && saved.retired_rows == 3),
        "{compacted:?}"
    );
    assert_eq!(store.draft_row_count().await.expect("count"), 1);
    assert_eq!(text_so_far(&mut store, &key).await, "abcd");
}

/// The journal's stored rows: ordinal, layout, cut, full size, and kept bytes.
async fn stored_rows(store: &mut SessionLogStore) -> Vec<(i64, String, i64, Option<i64>, i64)> {
    sqlx::query_as(
        "SELECT ordinal, layout, cut, full_byte_len, byte_len FROM session_drafts ORDER BY ordinal",
    )
    .fetch_all(store.connection.get().await.expect("writer connection"))
    .await
    .expect("rows")
}

fn size(text: &str) -> i64 {
    i64::try_from(text.len()).expect("size")
}

/// 390 KiB of three-byte characters whose start and end differ, so a cut shows which it kept.
fn over_limit_text() -> String {
    "頭".repeat(100 * 1024) + &"尾".repeat(30 * 1024)
}

/// What R32 keeps of a text part with nothing to escape: the most whole characters from its
/// start that fit 256 KiB, and from its end that fit 64 KiB.
fn kept_start_and_end(text: &str) -> String {
    let mut head = String::new();
    for character in text.chars() {
        if head.len() + character.len_utf8() > 256 * 1024 {
            break;
        }
        head.push(character);
    }
    let mut tail_reversed = String::new();
    for character in text.chars().rev() {
        if tail_reversed.len() + character.len_utf8() > 64 * 1024 {
            break;
        }
        tail_reversed.push(character);
    }
    head + &tail_reversed.chars().rev().collect::<String>()
}

/// Closes the store (waited for, as a stopped Router's file is), reopens the file, runs the
/// restart repair and returns the reply text it closed as interrupted.
async fn interrupted_reply_after_restart(
    folder: &tempfile::TempDir,
    store: SessionLogStore,
    key: &SessionLogKey,
) -> switchboard_session_payloads::BoundedText {
    store.close().await.expect("close");
    let mut restarted = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
        .await
        .expect("reopen");
    restarted.repair_open_work(AT_MS).await.expect("repair");
    let head = restarted.head(key).await.expect("head").expect("session");
    restarted
        .events_after(&head.history_id, 0, 10)
        .await
        .expect("events")
        .into_iter()
        .find_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemInterrupted { item } => match item.body {
                ItemBody::Assistant {
                    body: AssistantBody::Message { text },
                    ..
                } => Some(text),
                _ => None,
            },
            _ => None,
        })
        .expect("the interrupted reply")
}

/// A prompt that was handed back while a reply was being written: after a crash the reply
/// keeps its text, and the prompt waits in its place, paused, with its newest version.
#[tokio::test]
async fn a_crash_after_a_hand_back_keeps_the_unfinished_text_and_the_waiting_prompt() {
    use crate::CommandEvent;
    let (folder, mut store, key) = store_with_session("handed-back").await;
    let journal = open_item(&mut store, &key).await;
    let request = store.ids().mint_text(AT_MS);
    for command in [
        queued_command(1),
        CommandEvent::Claimed {
            turn_id: None,
            admission_id: "not sent".into(),
        },
        CommandEvent::HandedBack {
            queue_order: 1,
            entry_version: 2,
            reason: switchboard_session_payloads::CommandRefusalCode::TurnRunning,
        },
    ] {
        let saved = command_event(&store, &request, command);
        save_commands(&mut store, &key, vec![saved]).await;
    }
    save(
        &mut store,
        draft(&journal, 1, 1, DraftLayout::Replace, "so far"),
    )
    .await;

    let recovered = interrupted_reply_after_restart(&folder, store, &key).await;

    assert_eq!(recovered.text(), "so far");
    let mut store = SessionLogStore::open(&folder.path().join(crate::SESSION_LOG_FILE_NAME))
        .await
        .expect("reopen");
    let captured = store
        .capture_position(&key)
        .await
        .expect("capture")
        .expect("log");
    let waiting: Vec<_> = captured
        .waiting
        .iter()
        .map(|entry| {
            (
                entry.request_id.as_str(),
                entry.order,
                entry.version,
                entry.state,
            )
        })
        .collect();
    assert_eq!(
        waiting,
        [(request.as_str(), 1, 3, crate::WaitingState::Paused)]
    );
}

/// The Verifier's mixed-width case: the cut's start stops one byte short of 256 KiB because
/// the next character takes three. An Append must not move a byte of the kept end into the
/// start; what is saved and what a restart recovers is exactly R32's cut of the whole text.
#[tokio::test]
async fn an_append_to_a_cut_draft_keeps_its_start_and_rolls_only_its_end() {
    let (folder, mut store, key) = store_with_session("cut-mixed-width").await;
    let journal = open_item(&mut store, &key).await;
    let first = "語".repeat(90_000) + &"x".repeat(65_536);
    save(
        &mut store,
        draft(&journal, 1, 1, DraftLayout::Replace, &first),
    )
    .await;

    save(&mut store, draft(&journal, 1, 2, DraftLayout::Append, "!!")).await;
    let saved = store
        .draft_texts(&key, "item-1")
        .await
        .expect("drafts")
        .pop()
        .expect("one part");
    let recovered = interrupted_reply_after_restart(&folder, store, &key).await;

    let whole = format!("{first}!!");
    let expected = crate::draft_cut::keep_within_limit(DraftPart::Text, whole).text;
    assert_eq!(expected.len(), 327_679);
    assert_eq!(expected.matches('x').count(), 65_534);
    assert_eq!(
        saved.text, expected,
        "the stored text is R32's cut of the whole"
    );
    assert_eq!(saved.full_bytes, Some(335_538));
    assert_eq!(
        recovered.text(),
        expected,
        "a restart recovers the same cut"
    );
    assert_eq!(recovered.full_bytes().map(DecimalCount::get), Some(335_538));
}

#[tokio::test]
async fn a_draft_over_the_item_limit_is_saved_cut_with_its_full_size_and_restart_recovers_the_cut()
{
    let (folder, mut store, key) = store_with_session("cut").await;
    let journal = open_item(&mut store, &key).await;
    let text = over_limit_text();
    let full = size(&text);

    save(
        &mut store,
        draft(&journal, 1, 1, DraftLayout::Replace, &text),
    )
    .await;
    let rows_after_replace = stored_rows(&mut store).await;
    // An Append onto a cut journal is saved as one Replace of the cut whole.
    let appended = save(&mut store, draft(&journal, 1, 2, DraftLayout::Append, "!")).await;
    let rows_after_append = stored_rows(&mut store).await;
    let saved = store
        .draft_texts(&key, "item-1")
        .await
        .expect("drafts")
        .pop()
        .expect("one part");
    let recovered = interrupted_reply_after_restart(&folder, store, &key).await;

    let kept_once = kept_start_and_end(&text);
    let kept_after_append = kept_start_and_end(&format!("{text}!"));
    assert_eq!(
        rows_after_replace,
        [(1, "replace".to_owned(), 1, Some(full), size(&kept_once))]
    );
    assert!(
        matches!(appended, SessionLogMemberOutcome::DraftSaved(saved) if saved.saved_layout == DraftLayout::Replace && saved.retired_rows == 1),
        "{appended:?}"
    );
    assert_eq!(
        rows_after_append,
        [(
            2,
            "replace".to_owned(),
            1,
            Some(full + 1),
            size(&kept_after_append)
        )]
    );
    assert_eq!(saved.text, kept_after_append);
    assert_eq!(
        saved.full_bytes,
        Some(u64::try_from(full + 1).expect("size"))
    );
    assert!(recovered.is_cut(), "the recovered text says it was cut");
    assert_eq!(recovered.text(), kept_after_append);
    assert_eq!(
        recovered.full_bytes().map(DecimalCount::get),
        Some(u64::try_from(full + 1).expect("size")),
        "the recovered text keeps the full size"
    );
}

#[tokio::test]
async fn an_append_that_would_pass_the_item_limit_is_compacted_into_one_cut_replace() {
    let (_folder, mut store, key) = store_with_session("cut-append").await;
    let journal = open_item(&mut store, &key).await;
    save(&mut store, draft(&journal, 1, 1, DraftLayout::Replace, "é")).await;
    let addition = over_limit_text();

    let appended = save(
        &mut store,
        draft(&journal, 1, 2, DraftLayout::Append, &addition),
    )
    .await;
    let rows = stored_rows(&mut store).await;
    let saved = store
        .draft_texts(&key, "item-1")
        .await
        .expect("drafts")
        .pop()
        .expect("one part");

    let whole = format!("é{addition}");
    assert!(
        matches!(appended, SessionLogMemberOutcome::DraftSaved(saved) if saved.saved_layout == DraftLayout::Replace && saved.retired_rows == 1),
        "{appended:?}"
    );
    assert_eq!(
        rows,
        [(
            2,
            "replace".to_owned(),
            1,
            Some(size(&whole)),
            size(&saved.text)
        )]
    );
    assert!(saved.text.starts_with("é頭"), "the true start is kept");
    assert!(saved.text.ends_with("尾尾"), "the true end is kept");
    assert_eq!(
        saved.full_bytes,
        Some(u64::try_from(whole.len()).expect("size"))
    );
    assert!(saved.text.len() < whole.len());
}

#[hegel::test(test_cases = 40)]
fn the_journal_rebuilds_exactly_the_text_an_independent_record_holds(case: TestCase) {
    let steps = case.draw(
        gs::vecs(gs::tuples!(gs::booleans(), gs::text().max_size(6)))
            .min_size(1)
            .max_size(12),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let (_folder, mut store, key) = store_with_session("property").await;
        let journal = open_item(&mut store, &key).await;
        let mut expected = String::new();
        for (index, (replace, text)) in steps.iter().enumerate() {
            let revision = u64::try_from(index).expect("index") + 1;
            let layout = if *replace || index == 0 {
                expected.clone_from(text);
                DraftLayout::Replace
            } else {
                expected.push_str(text);
                DraftLayout::Append
            };
            let outcome = save(&mut store, draft(&journal, 1, revision, layout, text)).await;
            assert!(
                matches!(outcome, SessionLogMemberOutcome::DraftSaved(_)),
                "{outcome:?}"
            );
            assert_eq!(text_so_far(&mut store, &key).await, expected);
        }
    });
}
