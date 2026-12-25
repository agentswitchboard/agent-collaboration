use switchboard_session_payloads::ToolState;

use crate::{
    DraftLayout, DraftPart, DraftRowInput, ItemState, SearchReadScope, SearchSpeaker,
    SessionLogEventPayload, SessionLogEventRefusal, SessionLogGroupMember, SessionLogKey,
    SessionLogMemberOutcome, SessionLogSessionInput, SessionLogStore, TurnEndOutcome,
    session_log_test_support::{
        AT_MS, assistant_message, event, opened_store, shell_call, store_with_session,
    },
};

async fn commit(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    payloads: Vec<SessionLogEventPayload>,
) -> SessionLogMemberOutcome {
    let events = payloads
        .into_iter()
        .map(|payload| event(store, payload))
        .collect();
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("commit")
        .pop()
        .expect("one outcome")
}

#[tokio::test]
async fn a_finish_saves_the_event_view_row_and_search_entry_and_deletes_the_drafts_together() {
    let (_folder, mut store, key) = store_with_session("finish").await;
    commit(
        &mut store,
        &key,
        vec![SessionLogEventPayload::ItemOpened {
            item: assistant_message("item-1", 1, ""),
        }],
    )
    .await;
    let history_id = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    store
        .commit_group(
            &[SessionLogGroupMember::Draft(DraftRowInput {
                session_key: key.clone(),
                history_id,
                item_id: "item-1".parse().expect("item id"),
                part: DraftPart::Text,
                attempt: 1,
                revision: 1,
                extends_revision: 0,
                layout: DraftLayout::Replace,
                text: "half a draftword".to_owned(),
                captured_at_ms: AT_MS,
            })],
            AT_MS,
        )
        .await
        .expect("draft");
    let draft_hits = store
        .search("draftword", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");

    let finished = commit(
        &mut store,
        &key,
        vec![SessionLogEventPayload::ItemFinished {
            item: assistant_message("item-1", 1, "the finished reply"),
        }],
    )
    .await;
    let head = store.head(&key).await.expect("head").expect("session");
    let view = store.view(&head.history_id).await.expect("view");
    let hits = store
        .search("finished", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");

    assert!(draft_hits.is_empty(), "a draft is never indexed");
    assert!(
        matches!(finished, SessionLogMemberOutcome::EventsSaved { ref events, .. } if events.len() == 1 && events.first().map(|saved| saved.event_number) == Some(2))
    );
    assert_eq!(head.newest_event_number, 2);
    assert_eq!(view.len(), 1);
    assert!(view.iter().all(|row| row.state == ItemState::Finished));
    assert_eq!(hits.len(), 1);
    assert!(hits.iter().all(|hit| hit.speaker == SearchSpeaker::Agent));
    assert_eq!(store.draft_row_count().await.expect("drafts"), 0);
}

#[tokio::test]
async fn a_correction_replaces_the_search_entry_and_keeps_the_earlier_event() {
    let (_folder, mut store, key) = store_with_session("correct").await;
    commit(
        &mut store,
        &key,
        vec![SessionLogEventPayload::ItemFinished {
            item: assistant_message("item-1", 1, "oldword"),
        }],
    )
    .await;

    commit(
        &mut store,
        &key,
        vec![SessionLogEventPayload::ItemCorrected {
            item: assistant_message("item-1", 1, "newword"),
        }],
    )
    .await;
    let head = store.head(&key).await.expect("head").expect("session");
    let old = store
        .search("oldword", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");
    let new = store
        .search("newword", &SearchReadScope::ThisMachine, 10)
        .await
        .expect("search");
    let events = store
        .events_after(&head.history_id, 0, 10)
        .await
        .expect("events");

    assert!(old.is_empty());
    assert_eq!(new.len(), 1);
    assert_eq!(events.len(), 2, "the earlier event stays");
}

#[tokio::test]
async fn a_refused_member_leaves_the_rest_of_its_group_saved() {
    let (_folder, mut store, key) = store_with_session("refused").await;
    let turn = "turn-1".parse().expect("turn id");
    let refused = event(
        &store,
        SessionLogEventPayload::TurnEnded {
            turn_id: "turn-never-started".parse().expect("turn id"),
            outcome: TurnEndOutcome::Ended,
        },
    );
    let saved = event(
        &store,
        SessionLogEventPayload::TurnStarted { turn_id: turn },
    );

    let outcomes = store
        .commit_group(
            &[
                SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![refused],
                },
                SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![saved],
                },
            ],
            AT_MS,
        )
        .await
        .expect("commit");
    let head = store.head(&key).await.expect("head").expect("session");

    assert_eq!(
        outcomes.first(),
        Some(&SessionLogMemberOutcome::EventsRefused(
            SessionLogEventRefusal::TurnNotOpen
        ))
    );
    assert!(
        matches!(outcomes.get(1), Some(SessionLogMemberOutcome::EventsSaved { events, .. }) if events.first().map(|saved| saved.event_number) == Some(1))
    );
    assert_eq!(
        head.newest_event_number, 1,
        "the refused member used no number"
    );
}

#[tokio::test]
async fn ten_sessions_in_one_group_each_number_without_gap_or_repeat() {
    let (_folder, mut store) = opened_store().await;
    let mut keys = Vec::new();
    for index in 0..10 {
        let key = SessionLogKey::new(format!("session-{index}"));
        store
            .ensure_session(
                &SessionLogSessionInput {
                    session_key: key.clone(),
                    agent_kind: None,
                    agent_session_id: None,
                },
                AT_MS,
            )
            .await
            .expect("session");
        keys.push(key);
    }

    for round in 0..3 {
        let members = keys
            .iter()
            .map(|key| SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![event(
                    &store,
                    SessionLogEventPayload::TurnStarted {
                        turn_id: format!("turn-{round}").parse().expect("turn id"),
                    },
                )],
            })
            .collect::<Vec<_>>();
        store.commit_group(&members, AT_MS).await.expect("commit");
    }

    for key in &keys {
        let head = store.head(key).await.expect("head").expect("session");
        let numbers: Vec<u64> = store
            .events_after(&head.history_id, 0, 10)
            .await
            .expect("events")
            .iter()
            .map(|event| event.event_number)
            .collect();
        assert_eq!(numbers, [1, 2, 3]);
    }
}

#[tokio::test]
async fn the_view_rebuilt_from_the_log_matches_the_kept_view() {
    let (_folder, mut store, key) = store_with_session("rebuild").await;
    commit(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::ItemOpened {
                item: assistant_message("item-2", 2, ""),
            },
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("item-1", 1, "first"),
            },
            SessionLogEventPayload::ItemOpened {
                item: shell_call("tool-3", 3, "ls", ToolState::Pending),
            },
        ],
    )
    .await;
    commit(
        &mut store,
        &key,
        vec![
            SessionLogEventPayload::ItemFinished {
                item: assistant_message("item-2", 2, "second"),
            },
            SessionLogEventPayload::ItemCorrected {
                item: assistant_message("item-1", 1, "first, corrected"),
            },
        ],
    )
    .await;
    let head = store.head(&key).await.expect("head").expect("session");

    let kept = store.view(&head.history_id).await.expect("view");
    let rebuilt = store
        .rebuild_view_from_log(&head.history_id)
        .await
        .expect("rebuild");

    assert_eq!(kept, rebuilt);
    assert_eq!(
        kept.iter().map(|row| row.place).collect::<Vec<_>>(),
        [1, 2, 3]
    );
}

#[hegel::test(test_cases = 40)]
fn row_fault_generated_groups_save_exactly_the_valid_members(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut damaged = case.draw(gs::vecs(gs::booleans()).max_size(8));
    damaged.extend([false, true, false]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let (_folder, mut store) = opened_store().await;
        let mut members = Vec::new();
        let mut expected = Vec::new();
        for (index, bad) in damaged.into_iter().enumerate() {
            let session_key = SessionLogKey::new(format!("session-{index}"));
            let head = store
                .ensure_session(
                    &SessionLogSessionInput {
                        session_key: session_key.clone(),
                        agent_kind: None,
                        agent_session_id: None,
                    },
                    AT_MS,
                )
                .await
                .expect("session");
            if bad {
                sqlx::query(
                    "UPDATE session_histories SET newest_event_number = X'ff' WHERE history_id = ?",
                )
                .bind(head.history_id.as_str())
                .execute(&mut store.connection)
                .await
                .expect("wrong type");
            }
            let saved = event(
                &store,
                SessionLogEventPayload::TurnStarted {
                    turn_id: "new-turn".parse().expect("turn"),
                },
            );
            expected.push((head.history_id, bad, saved.event_id.clone()));
            members.push(SessionLogGroupMember::Events {
                session_key,
                events: vec![saved],
            });
        }
        let outcomes = store.commit_group(&members, AT_MS).await.expect("group");
        assert_eq!(outcomes.len(), expected.len());
        for ((history, bad, id), outcome) in expected.into_iter().zip(outcomes) {
            assert_eq!(
                matches!(outcome, SessionLogMemberOutcome::EventsSaved { .. }),
                !bad
            );
            assert_eq!(
                store.find_event(&id).await.expect("find"),
                (!bad).then_some((history, 1))
            );
        }
    });
}
