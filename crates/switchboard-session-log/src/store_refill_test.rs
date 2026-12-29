use crate::{
    SessionLogEventPayload as Event, SessionLogGroupMember as Member, SessionLogMemberOutcome,
    session_log_test_support::{AT_MS, assistant_message, event, store_with_session},
};

#[tokio::test]
async fn replay_refuses_a_changed_prefix_and_atomically_corrects_an_interruption() {
    let (_root, mut store, key) = store_with_session("interrupted").await;
    let turn_id = "turn-1"
        .parse::<switchboard_session_payloads::TurnId>()
        .unwrap();
    let mut prefix = assistant_message("prior", 1, "prefix");
    prefix.turn = None;
    let partial = assistant_message("saved", 2, "par");
    let events = [
        Event::ItemFinished {
            item: prefix.clone(),
        },
        Event::TurnStarted {
            turn_id: turn_id.clone(),
        },
        Event::ItemOpened {
            item: partial.clone(),
        },
        Event::ItemInterrupted { item: partial },
        Event::TurnInterrupted {
            turn_id: turn_id.clone(),
        },
    ]
    .into_iter()
    .map(|payload| event(&store, payload))
    .collect();
    let outcome = store
        .commit_group(
            &[Member::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome.as_slice(),
        [SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    let head = store.head(&key).await.unwrap().unwrap();
    let replay = vec![
        prefix,
        assistant_message("new", 2, "partial reply"),
        assistant_message("tail", 3, "end"),
    ];
    let mut wrong = replay.clone();
    wrong.first_mut().unwrap().body = assistant_message("bad", 1, "different").body;
    assert!(
        store
            .refill_or_backfill(&key, wrong)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.head(&key).await.unwrap(), Some(head.clone()));
    let plan = store
        .refill_or_backfill(&key, replay.clone())
        .await
        .unwrap();
    assert!(
        matches!(plan.as_slice(),[(Event::ItemCorrected{item},_),(Event::ItemFinished{..},_),(Event::Refilled{refilled_items:2,..},_)] if item.id.as_str()=="saved")
    );
    let events = plan
        .into_iter()
        .map(|(payload, context)| crate::NewSessionLogEvent {
            context,
            ..event(&store, payload)
        })
        .collect();
    let member = Member::Events {
        session_key: key.clone(),
        events,
    };
    let outcome = store
        .commit_group(std::slice::from_ref(&member), AT_MS)
        .await
        .unwrap();
    assert!(matches!(
        outcome.as_slice(),
        [SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    let state: String =
        sqlx::query_scalar("SELECT turn_state FROM session_turns WHERE history_id=? AND turn_id=?")
            .bind(head.history_id.as_str())
            .bind(turn_id.as_str())
            .fetch_one(store.connection.get().await.unwrap())
            .await
            .unwrap();
    assert_eq!(state, "ended");
    let view = store.view(&head.history_id).await.unwrap();
    assert_eq!(view.len(), 3);
    assert_eq!(
        view,
        store.rebuild_view_from_log(&head.history_id).await.unwrap()
    );
    assert!(
        store
            .refill_or_backfill(&key, replay)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        store
            .commit_group(&[member], AT_MS)
            .await
            .unwrap()
            .as_slice(),
        [SessionLogMemberOutcome::EventsRefused(_)]
    ));
}
#[tokio::test]
async fn unseen_history_is_backfilled_once() {
    let (_root, mut store, key) = store_with_session("new").await;
    let replay = vec![
        assistant_message("first", 1, "one"),
        assistant_message("second", 2, "two"),
    ];
    let plan = store
        .refill_or_backfill(&key, replay.clone())
        .await
        .unwrap();
    assert_eq!(plan.len(), 2);
    let events = plan
        .into_iter()
        .map(|(payload, context)| crate::NewSessionLogEvent {
            context,
            ..event(&store, payload)
        })
        .collect();
    let outcome = store
        .commit_group(
            &[Member::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .unwrap();
    assert!(matches!(
        outcome.as_slice(),
        [SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    assert!(
        store
            .refill_or_backfill(&key, replay)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.head(&key).await.unwrap().unwrap().newest_event_number,
        2
    );
}
