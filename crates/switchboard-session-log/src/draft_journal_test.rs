use hegel::{TestCase, generators as gs};

use crate::{
    DraftBounds, DraftLayout, DraftPart, DraftRefusal, DraftRowInput, SessionLogEventPayload,
    SessionLogGroupMember, SessionLogKey, SessionLogMemberOutcome, SessionLogStore,
    fold_draft_rows,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};

fn draft(
    key: &SessionLogKey,
    attempt: u32,
    revision: u64,
    layout: DraftLayout,
    text: &str,
) -> DraftRowInput {
    DraftRowInput {
        session_key: key.clone(),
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

async fn open_item(store: &mut SessionLogStore, key: &SessionLogKey) {
    let opened = event(
        store,
        SessionLogEventPayload::ItemOpened {
            item: assistant_message("item-1", 1, ""),
        },
    );
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![opened],
            }],
            AT_MS,
        )
        .await
        .expect("open item");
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
    open_item(&mut store, &key).await;

    for (revision, layout, text) in [
        (1, DraftLayout::Replace, "abc"),
        (2, DraftLayout::Append, "def"),
        (3, DraftLayout::Replace, "é"),
        (4, DraftLayout::Append, "!"),
    ] {
        let outcome = save(&mut store, draft(&key, 1, revision, layout, text)).await;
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
    open_item(&mut store, &key).await;
    save(&mut store, draft(&key, 2, 1, DraftLayout::Replace, "first")).await;
    save(
        &mut store,
        draft(&key, 2, 2, DraftLayout::Append, " second"),
    )
    .await;

    let stale = save(&mut store, draft(&key, 2, 1, DraftLayout::Replace, "old")).await;
    let duplicate = save(&mut store, draft(&key, 2, 2, DraftLayout::Append, " again")).await;
    let gap = save(
        &mut store,
        draft(&key, 2, 4, DraftLayout::Append, " skipped"),
    )
    .await;
    let wrong_base = save(
        &mut store,
        DraftRowInput {
            extends_revision: 1,
            ..draft(&key, 2, 3, DraftLayout::Append, " based on one")
        },
    )
    .await;
    let old_attempt = save(
        &mut store,
        draft(&key, 1, 3, DraftLayout::Append, " old run"),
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
async fn a_draft_for_a_finished_item_is_refused_inside_the_save() {
    let (_folder, mut store, key) = store_with_session("finished").await;
    open_item(&mut store, &key).await;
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

    let late = save(&mut store, draft(&key, 1, 1, DraftLayout::Replace, "late")).await;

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
    open_item(&mut store, &key).await;
    save(&mut store, draft(&key, 1, 1, DraftLayout::Replace, "a")).await;
    save(&mut store, draft(&key, 1, 2, DraftLayout::Append, "b")).await;
    save(&mut store, draft(&key, 1, 3, DraftLayout::Append, "c")).await;

    let compacted = save(&mut store, draft(&key, 1, 4, DraftLayout::Append, "d")).await;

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
        open_item(&mut store, &key).await;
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
            let outcome = save(&mut store, draft(&key, 1, revision, layout, text)).await;
            assert!(
                matches!(outcome, SessionLogMemberOutcome::DraftSaved(_)),
                "{outcome:?}"
            );
            assert_eq!(text_so_far(&mut store, &key).await, expected);
        }
    });
}
