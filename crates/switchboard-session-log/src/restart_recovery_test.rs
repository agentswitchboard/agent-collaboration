use switchboard_session_payloads::{AssistantBody, ItemBody};

use crate::{
    DraftLayout, DraftPart, DraftRowInput, ItemState, SessionLogEventContext, SessionLogEventId,
    SessionLogEventPayload, SessionLogGroupMember, SessionLogKey, SessionLogStore, WaitCloseState,
    WaitLocalState,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};

async fn open_turn_item_and_wait(store: &mut SessionLogStore, key: &SessionLogKey) {
    let turn = event(
        store,
        SessionLogEventPayload::TurnStarted {
            turn_id: "turn-1".parse().expect("turn id"),
        },
    );
    let item = event(
        store,
        SessionLogEventPayload::ItemOpened {
            item: assistant_message("item-1", 1, ""),
        },
    );
    let wait = crate::NewSessionLogEvent {
        event_id: SessionLogEventId::mint(store.ids(), AT_MS),
        request_id: String::new(),
        payload: SessionLogEventPayload::ApprovalWaitOpened {
            private_ref: format!("wait-{}", key.as_str()),
            turn_id: Some("turn-1".parse().expect("turn id")),
            item_id: Some("item-1".parse().expect("item id")),
        },
        context: SessionLogEventContext {
            router_run_id: Some("run-1".to_owned()),
            ..SessionLogEventContext::default()
        },
    };
    let history_id = store
        .head(key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    store
        .commit_group(
            &[
                SessionLogGroupMember::Events {
                    session_key: key.clone(),
                    events: vec![turn, item, wait],
                },
                SessionLogGroupMember::Draft(DraftRowInput {
                    session_key: key.clone(),
                    history_id,
                    item_id: "item-1".parse().expect("item id"),
                    part: DraftPart::Text,
                    attempt: 1,
                    revision: 1,
                    extends_revision: 0,
                    layout: DraftLayout::Replace,
                    text: "saved so far".to_owned(),
                    captured_at_ms: AT_MS,
                }),
            ],
            AT_MS,
        )
        .await
        .expect("open work");
}

async fn add_session(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = SessionLogKey::new(name);
    store
        .ensure_session(
            &crate::SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: Some("claude".to_owned()),
                agent_session_id: None,
            },
            AT_MS,
        )
        .await
        .expect("session");
    key
}

/// A session an earlier run left with an open turn, item, draft and approval wait.
async fn with_open_work(store: &mut SessionLogStore, name: &str) -> SessionLogKey {
    let key = add_session(store, name).await;
    open_turn_item_and_wait(store, &key).await;
    key
}

#[tokio::test]
async fn a_restart_closes_each_open_turn_item_and_wait_once_with_the_last_saved_text() {
    let (_folder, mut store, key) = store_with_session("repair").await;
    open_turn_item_and_wait(&mut store, &key).await;

    let first = store.repair_open_work(AT_MS).await.expect("repair");
    let second = store.repair_open_work(AT_MS).await.expect("second repair");
    let head = store.head(&key).await.expect("head").expect("session");
    let events = store
        .events_after(&head.history_id, 3, 10)
        .await
        .expect("events");
    let view = store.view(&head.history_id).await.expect("view");
    let waits = store.approval_waits().await.expect("waits");

    assert_eq!((first.items, first.turns, first.waits), (1, 1, 1));
    assert!(
        !second.closed_anything(),
        "a repair already saved is skipped"
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.record.payload.kind())
            .collect::<Vec<_>>(),
        ["approvalWaitClosed", "itemInterrupted", "turnInterrupted"]
    );
    assert_eq!(
        events.first().map(|event| &event.record.payload),
        Some(&SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: "wait-repair".to_owned(),
            turn_id: Some("turn-1".parse().expect("turn id")),
            item_id: Some("item-1".parse().expect("item id")),
            local_state: WaitCloseState::Interrupted,
        }),
        "the repair's close names the same turn and item as the open"
    );
    assert!(view.iter().all(|row| row.state == ItemState::Interrupted));
    assert!(view.iter().any(|row| matches!(
        &row.item.body,
        ItemBody::Assistant { body: AssistantBody::Message { text }, .. } if text.text() == "saved so far"
    )));
    assert!(
        waits
            .iter()
            .all(|wait| wait.local_state == WaitLocalState::Interrupted)
    );
    assert_eq!(store.draft_row_count().await.expect("drafts"), 0);
}

#[tokio::test]
async fn an_idle_session_gets_no_new_event_on_restart() {
    let (_folder, mut store, key) = store_with_session("idle").await;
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

    let report = store.repair_open_work(AT_MS).await.expect("repair");
    let head = store.head(&key).await.expect("head").expect("session");

    assert!(!report.closed_anything());
    assert_eq!(head.newest_event_number, 1);
}

#[path = "restart_row_faults_test.rs"]
mod row_faults;
