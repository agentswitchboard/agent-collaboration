use hegel::{TestCase, generators as gs};

use crate::{
    DraftBounds, DraftLayout, DraftPart, DraftRefusal, DraftRowInput, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogHistoryId, SessionLogKey, SessionLogMemberOutcome,
    SessionLogStore, fold_draft_rows,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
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
