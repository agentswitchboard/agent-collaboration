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

#[tokio::test]
async fn moving_a_saved_item_is_refused_before_any_write() {
    let (_folder, mut store, key) = store_with_session("fixed").await;
    let original = assistant_message("one", 42, "saved");
    let moved = assistant_message("one", 7, "moved");
    for (valid, invalid) in [
        (
            Some(SessionLogEventPayload::ItemOpened {
                item: original.clone(),
            }),
            SessionLogEventPayload::ItemFinished {
                item: moved.clone(),
            },
        ),
        (
            None,
            SessionLogEventPayload::ItemInterrupted {
                item: moved.clone(),
            },
        ),
        (
            Some(SessionLogEventPayload::ItemFinished { item: original }),
            SessionLogEventPayload::ItemCorrected { item: moved },
        ),
    ] {
        if let Some(payload) = valid {
            assert!(matches!(
                commit(&mut store, &key, vec![payload]).await,
                SessionLogMemberOutcome::EventsSaved { .. }
            ));
        }
        let head = store.head(&key).await.expect("head").expect("session");
        assert_eq!(
            commit(
                &mut store,
                &key,
                vec![SessionLogEventPayload::ItemOpened {
                    item: assistant_message("one", 9, "duplicate"),
                }]
            )
            .await,
            SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::ItemAlreadyOpen)
        );
        let view = store.view(&head.history_id).await.expect("view");
        let events = store
            .events_after(&head.history_id, 0, 10)
            .await
            .expect("events");
        assert_eq!(
            commit(
                &mut store,
                &key,
                vec![
                    SessionLogEventPayload::ItemFinished {
                        item: assistant_message("sibling", 43, "must roll back"),
                    },
                    invalid
                ]
            )
            .await,
            SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::ItemPlaceChanged)
        );
        assert_eq!(store.head(&key).await.expect("head").as_ref(), Some(&head));
        assert_eq!(store.view(&head.history_id).await.expect("view"), view);
        assert_eq!(
            store
                .events_after(&head.history_id, 0, 10)
                .await
                .expect("events"),
            events
        );
    }
}

#[tokio::test]
async fn captures_keep_the_highest_place_even_when_items_arrive_out_of_order() {
    let (_folder, mut store, key) = store_with_session("places").await;
    let mut cuts = vec![
        store
            .capture_position(&key)
            .await
            .expect("capture")
            .expect("log")
            .cut,
    ];
    for payload in [
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn"),
        },
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("later", 42, "high"),
        },
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("earlier", 7, "low"),
        },
        SessionLogEventPayload::ItemCorrected {
            item: assistant_message("earlier", 7, "edited"),
        },
        SessionLogEventPayload::TurnInterrupted {
            turn_id: "turn-1".parse().expect("turn"),
        },
    ] {
        assert!(matches!(
            commit(&mut store, &key, vec![payload]).await,
            SessionLogMemberOutcome::EventsSaved { .. }
        ));
        cuts.push(
            store
                .capture_position(&key)
                .await
                .expect("capture")
                .expect("log")
                .cut,
        );
    }
    assert_eq!(
        cuts.iter()
            .map(|cut| cut.last_item_place)
            .collect::<Vec<_>>(),
        [0, 0, 42, 42, 42, 42]
    );
    let history = store
        .head(&key)
        .await
        .expect("head")
        .expect("log")
        .history_id;
    let newest = crate::PlaceWindow::Older {
        before: None,
        limit: 64,
    };
    for pin in cuts.iter().take(2) {
        assert!(
            store
                .items_as_of(&history, *pin, newest)
                .await
                .expect("before items")
                .is_empty()
        );
    }
    let page = store
        .items_as_of(&history, cuts[2], newest)
        .await
        .expect("pin");
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].item, assistant_message("later", 42, "high"));
    assert!(
        store
            .items_as_of(
                &history,
                cuts[5],
                crate::PlaceWindow::Older {
                    before: Some(0),
                    limit: 64
                }
            )
            .await
            .expect("before zero")
            .is_empty()
    );
}

#[tokio::test]
async fn a_repeated_open_only_updates_the_same_open_tool_in_place() {
    use SessionLogEventPayload::{ItemFinished, ItemOpened};
    let (_folder, mut store, key) = store_with_session("tool").await;
    let call = shell_call("a", 1, "pwd", ToolState::Pending);
    let message = assistant_message("b", 2, "");
    assert!(matches!(
        commit(
            &mut store,
            &key,
            vec![
                ItemOpened { item: call.clone() },
                ItemOpened { item: message }
            ]
        )
        .await,
        SessionLogMemberOutcome::EventsSaved { .. }
    ));
    let mut changed_turn = call.clone();
    changed_turn.turn = None;
    let mut changed_time = call.clone();
    changed_time.first_seen_at_ms = 2_u64.try_into().unwrap();
    let mut changed_group = call.clone();
    let switchboard_session_payloads::ItemBody::Assistant { group, .. } = &mut changed_group.body
    else {
        panic!("assistant")
    };
    group.id = "another".parse().unwrap();
    for item in [
        assistant_message("a", 1, ""),
        shell_call("b", 2, "pwd", ToolState::Pending),
        changed_turn,
        changed_time,
        changed_group,
    ] {
        assert_eq!(
            commit(&mut store, &key, vec![ItemOpened { item }]).await,
            SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::ItemAlreadyOpen)
        );
    }
    let mut moved = call.clone();
    moved.order = 3_u64.into();
    assert_eq!(
        commit(&mut store, &key, vec![ItemOpened { item: moved }]).await,
        SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::ItemPlaceChanged)
    );
    assert!(matches!(
        commit(&mut store, &key, vec![ItemFinished { item: call.clone() }]).await,
        SessionLogMemberOutcome::EventsSaved { .. }
    ));
    assert_eq!(
        commit(&mut store, &key, vec![ItemOpened { item: call }]).await,
        SessionLogMemberOutcome::EventsRefused(SessionLogEventRefusal::ItemAlreadyOpen)
    );
}

#[tokio::test]
async fn a_tool_refresh_prepared_before_replacement_cannot_open_an_item_in_the_new_history() {
    use SessionLogEventPayload::ItemOpened;
    let (_folder, mut store, key) = store_with_session("refresh").await;
    let item = shell_call("run", 1, "p", ToolState::Pending);
    assert!(matches!(
        commit(&mut store, &key, vec![ItemOpened { item }]).await,
        SessionLogMemberOutcome::EventsSaved { .. }
    ));
    let mut refresh = event(
        &store,
        ItemOpened {
            item: shell_call("run", 1, "pwd", ToolState::Pending),
        },
    );
    refresh.context.refresh_open_tool = true;
    let history = store
        .replace_history(&key, false, AT_MS)
        .await
        .expect("replace");
    let answer = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events: vec![refresh],
            }],
            AT_MS,
        )
        .await
        .expect("commit");
    assert_eq!(
        answer,
        [SessionLogMemberOutcome::EventsRefused(
            SessionLogEventRefusal::ItemNotOpen
        )]
    );
    assert!(
        store
            .events_after(&history, 0, 1)
            .await
            .expect("read")
            .is_empty()
    );
}
