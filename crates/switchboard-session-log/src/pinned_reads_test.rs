use crate::{
    HistoryStanding, ItemCut, PlaceWindow, SessionLogEventPayload, SessionLogGroupMember,
    SessionLogKey, SessionLogSessionInput, SessionLogStore,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session, user_message},
};

async fn commit(store: &mut SessionLogStore, key: &SessionLogKey, payload: SessionLogEventPayload) {
    let events = vec![event(store, payload)];
    store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("commit");
}

fn texts(items: &[crate::ItemAsOf]) -> Vec<(u64, u64, String)> {
    items
        .iter()
        .map(|read| {
            let text = match &read.item.body {
                switchboard_session_payloads::ItemBody::Assistant {
                    body: switchboard_session_payloads::AssistantBody::Message { text },
                    ..
                }
                | switchboard_session_payloads::ItemBody::User {
                    body: switchboard_session_payloads::UserBody::Message { text, .. },
                } => text.text().to_owned(),
                _ => String::new(),
            };
            (read.place, read.event_number, text)
        })
        .collect()
}

#[tokio::test]
async fn a_read_as_of_n_shows_each_items_body_at_n_and_hides_items_saved_after_n() {
    let (_folder, mut store, key) = store_with_session("pinned").await;
    // 1: user asks, 2: reply opens, 3: reply finishes, 4: reply corrected, 5: second user item.
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: user_message("ask", 1, "question"),
        },
    )
    .await;
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemOpened {
            item: assistant_message("reply", 2, ""),
        },
    )
    .await;
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: assistant_message("reply", 2, "first answer"),
        },
    )
    .await;
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemCorrected {
            item: assistant_message("reply", 2, "corrected answer"),
        },
    )
    .await;
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: user_message("again", 3, "follow-up"),
        },
    )
    .await;
    let head = store.head(&key).await.expect("head").expect("session");
    let history = head.history_id;
    // All three reads use the same join bound. Only the event number selects the version.
    let cut = |event_number| ItemCut {
        event_number,
        last_item_place: head.last_item_place,
    };
    let all = PlaceWindow::Older {
        before: None,
        limit: 10,
    };

    let at_three = store
        .items_as_of(&history, cut(3), all)
        .await
        .expect("read");
    assert_eq!(
        texts(&at_three),
        vec![
            (2, 3, "first answer".to_owned()),
            (1, 1, "question".to_owned())
        ],
        "as of 3 the reply reads finished, the correction and the later item are absent"
    );
    let at_two = store
        .items_as_of(&history, cut(2), all)
        .await
        .expect("read");
    assert_eq!(
        texts(&at_two),
        vec![(2, 2, String::new()), (1, 1, "question".to_owned())]
    );
    let at_five = store
        .items_as_of(&history, cut(5), all)
        .await
        .expect("read");
    assert_eq!(
        texts(&at_five),
        vec![
            (3, 5, "follow-up".to_owned()),
            (2, 4, "corrected answer".to_owned()),
            (1, 1, "question".to_owned()),
        ]
    );

    let newer = store
        .items_as_of(&history, cut(5), PlaceWindow::Newer { after: 1, limit: 1 })
        .await
        .expect("read");
    assert_eq!(texts(&newer), vec![(2, 4, "corrected answer".to_owned())]);
    let older = store
        .items_as_of(
            &history,
            cut(5),
            PlaceWindow::Older {
                before: Some(3),
                limit: 1,
            },
        )
        .await
        .expect("read");
    assert_eq!(texts(&older), vec![(2, 4, "corrected answer".to_owned())]);

    let one = store
        .item_as_of(&history, "reply", 3)
        .await
        .expect("read")
        .expect("saved by 3");
    assert_eq!(one.event_number, 3);
    assert!(
        store
            .item_as_of(&history, "again", 4)
            .await
            .expect("read")
            .is_none(),
        "an item first saved after N does not exist as of N"
    );
}

#[tokio::test]
async fn a_replaced_history_reports_itself_replaced_only_to_its_own_session() {
    let (_folder, mut store, key) = store_with_session("replaced").await;
    let other = SessionLogKey::new("other");
    store
        .ensure_session(
            &SessionLogSessionInput {
                session_key: other.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .expect("other session");
    commit(
        &mut store,
        &key,
        SessionLogEventPayload::ItemFinished {
            item: user_message("ask", 1, "question"),
        },
    )
    .await;
    let first = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    store
        .replace_history(&key, false, AT_MS)
        .await
        .expect("replace");
    assert_eq!(
        store
            .history_standing(&key, &first)
            .await
            .expect("standing"),
        Some(HistoryStanding {
            newest_event_number: 1,
            replaced: true,
        })
    );
    assert_eq!(
        store
            .history_standing(&other, &first)
            .await
            .expect("standing"),
        None,
        "another session's history reads as unknown, like one never issued"
    );
}

#[path = "pinned_reads_cost_test.rs"]
mod cost;

#[path = "unreadable_items_test.rs"]
mod unreadable_items;
