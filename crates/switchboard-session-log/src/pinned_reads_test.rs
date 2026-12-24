use crate::{
    HistoryStanding, PlaceWindow, SessionLogEventPayload, SessionLogGroupMember, SessionLogKey,
    SessionLogSessionInput, SessionLogStore,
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
    let history = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    let all = PlaceWindow::Older {
        before: None,
        limit: 10,
    };

    let at_three = store.items_as_of(&history, 3, all).await.expect("read");
    assert_eq!(
        texts(&at_three),
        vec![
            (2, 3, "first answer".to_owned()),
            (1, 1, "question".to_owned())
        ],
        "as of 3 the reply reads finished, the correction and the later item are absent"
    );
    let at_two = store.items_as_of(&history, 2, all).await.expect("read");
    assert_eq!(
        texts(&at_two),
        vec![(2, 2, String::new()), (1, 1, "question".to_owned())]
    );
    let at_five = store.items_as_of(&history, 5, all).await.expect("read");
    assert_eq!(
        texts(&at_five),
        vec![
            (3, 5, "follow-up".to_owned()),
            (2, 4, "corrected answer".to_owned()),
            (1, 1, "question".to_owned()),
        ]
    );

    let newer = store
        .items_as_of(&history, 5, PlaceWindow::Newer { after: 1, limit: 1 })
        .await
        .expect("read");
    assert_eq!(texts(&newer), vec![(2, 4, "corrected answer".to_owned())]);
    let older = store
        .items_as_of(
            &history,
            5,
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

const COST_WINDOWS: [PlaceWindow; 3] = [
    PlaceWindow::Older {
        before: None,
        limit: 64,
    },
    PlaceWindow::Older {
        before: Some(65),
        limit: 64,
    },
    PlaceWindow::Newer {
        after: 1,
        limit: 64,
    },
];

fn check_plan(rows: &[sqlx::sqlite::SqliteRow], alias: &str) {
    use sqlx::Row;
    let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
    eprintln!("{details:#?}");
    assert!(details.iter().all(|line| !line.starts_with("SCAN ")));
    assert!(details.iter().any(|line| line.starts_with(&format!(
        "SEARCH {alias} USING INDEX session_events_by_item (history_id=? AND item_id=? AND event_number"
    ))));
}

#[tokio::test]
async fn pinned_queries_seek_the_latest_event_by_history_and_item() {
    let (_folder, mut store, key) = store_with_session("plans").await;
    let history = store
        .head(&key)
        .await
        .expect("head")
        .expect("session")
        .history_id;
    use sqlx::Row;
    let waiting_plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        crate::command_store::WAITING_PROMPTS_FOLD_SQL
    )))
    .bind(history.as_str())
    .bind(0_i64)
    .bind(206_i64)
    .bind(512_i64)
    .fetch_all(&mut store.connection)
    .await
    .expect("waiting plan");
    let details: Vec<String> = waiting_plan.iter().map(|row| row.get("detail")).collect();
    eprintln!("waiting fold: {details:?}");
    assert_eq!(
        details,
        [
            "SEARCH session_events USING INDEX session_events_commands_by_history (history_id=? AND event_number>? AND event_number<?)"
        ]
    );
    let bound_plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::MAX_PLACE_AT_PIN
    )))
    .bind(history.as_str())
    .bind(206_i64)
    .fetch_all(&mut store.connection)
    .await
    .expect("bound plan");
    let details: Vec<String> = bound_plan.iter().map(|row| row.get("detail")).collect();
    eprintln!("pin bound: {details:?}");
    assert!(
        matches!(details.as_slice(),[seek] if seek.starts_with("SEARCH session_events USING INDEX sqlite_autoindex_session_events_2 (history_id=? AND event_number"))
    );
    for window in COST_WINDOWS {
        let super::PageStatement {
            sql,
            after,
            through,
            limit,
        } = super::page_statement(window, 100).expect("window");
        let plan = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .bind(history.as_str())
            .bind(after)
            .bind(through)
            .bind(206_i64)
            .bind(i64::from(limit))
            .fetch_all(&mut store.connection)
            .await
            .expect("page plan");
        eprintln!("{window:?}");
        check_plan(&plan, "latest");
        assert!(plan.iter().any(|row|row.get::<String,_>("detail").starts_with("SEARCH items USING INDEX session_items_by_place (history_id=? AND place>? AND place<?)")));
    }
    let plan = sqlx::query(sqlx::AssertSqlSafe(format!(
        "EXPLAIN QUERY PLAN {}",
        super::item_statement()
    )))
    .bind(history.as_str())
    .bind("reply-1")
    .bind(206_i64)
    .fetch_all(&mut store.connection)
    .await
    .expect("point plan");
    check_plan(&plan, "events");
}

async fn seed_history(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    size: u64,
) -> Vec<crate::ItemAsOf> {
    let mut expected = Vec::new();
    let mut events = Vec::new();
    for place in 1..=size {
        let id = format!("reply-{place}");
        let item = assistant_message(&id, place, &format!("answer {place}"));
        events.push(event(
            store,
            SessionLogEventPayload::ItemOpened {
                item: assistant_message(&id, place, ""),
            },
        ));
        events.push(event(
            store,
            SessionLogEventPayload::ItemFinished { item: item.clone() },
        ));
        expected.push(crate::ItemAsOf {
            place,
            event_number: place * 2,
            item,
        });
    }
    // A later wait names the same item but must never displace its corrected body.
    for read in expected.iter_mut().take(3) {
        read.item = assistant_message(read.item.id.as_str(), read.place, "revised");
        events.push(event(
            store,
            SessionLogEventPayload::ItemCorrected {
                item: read.item.clone(),
            },
        ));
        read.event_number = u64::try_from(events.len()).expect("event number");
        let mut wait = event(
            store,
            SessionLogEventPayload::ApprovalWaitOpened {
                private_ref: format!("{}-wait-{}", key.as_str(), read.place),
                turn_id: None,
                item_id: Some(read.item.id.clone()),
            },
        );
        wait.context.router_run_id = Some("cost-run".to_owned());
        events.push(wait);
    }
    let outcomes = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("seed");
    assert!(matches!(
        outcomes.as_slice(),
        [crate::SessionLogMemberOutcome::EventsSaved { .. }]
    ));
    expected
}

// SQLITE-COST-01 measures each complete store call, excluding seed and plan inspection.
#[tokio::test]
async fn pinned_reads_do_not_walk_the_history_for_each_item() {
    for with_commands in [false, true] {
        compare_page_costs(with_commands).await;
    }
}

async fn compare_page_costs(with_commands: bool) {
    let mut matching = Vec::new();
    let mut unrelated = Vec::new();
    let mut later = Vec::new();
    for size in [100, 5_000] {
        let (_folder, mut store, key) = store_with_session("work").await;
        let expected = seed_history(&mut store, &key, size).await;
        let (pin, waiting) = seed_pin(&mut store, &key, with_commands).await;
        matching.push(measure_reads(&mut store, &key, &expected, pin, &waiting).await);
        let other = SessionLogKey::new("fixed");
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
            .expect("second session");
        let fixed = seed_history(&mut store, &other, 100).await;
        let (pin, waiting) = seed_pin(&mut store, &other, with_commands).await;
        unrelated.push(measure_reads(&mut store, &other, &fixed, pin, &waiting).await);

        // Keep N and its answers fixed while this history gains items after the pin.
        let (_pinned_folder, mut store, other) = store_with_session("pinned").await;
        let fixed = seed_history(&mut store, &other, 100).await;
        let (pin, waiting) = seed_pin(&mut store, &other, with_commands).await;
        let events = (101..=100 + size)
            .map(|place| {
                event(
                    &store,
                    SessionLogEventPayload::ItemFinished {
                        item: assistant_message(&format!("later-{place}"), place, "after pin"),
                    },
                )
            })
            .collect();
        let result = store
            .commit_group(
                &[SessionLogGroupMember::Events {
                    session_key: other.clone(),
                    events,
                }],
                AT_MS,
            )
            .await
            .expect("later writes");
        assert!(
            matches!(result.as_slice(), [crate::SessionLogMemberOutcome::EventsSaved {events,..}] if u64::try_from(events.len()) == Ok(size))
        );
        later.push(measure_reads(&mut store, &other, &fixed, pin, &waiting).await);
    }
    for (name, costs) in [
        ("matching", matching),
        ("unrelated", unrelated),
        ("after pin", later),
    ] {
        eprintln!(
            "commands={with_commands} {name} 100/5000 VM steps [waiting, newest items/page, oldest items/page, newer items/page, past end items/page, early, late, miss]: {costs:?}"
        );
        for (small, large) in costs[0].iter().zip(&costs[1]) {
            assert!(
                *small > 0 && *large > 0 && *large < 2 * small,
                "{name} VM steps: {costs:?}"
            );
        }
    }
}

#[tokio::test]
async fn settled_commands_do_not_increase_page_work_at_a_fixed_waiting_count() {
    use crate::session_log_test_support::{command_event, queued_command, save_commands};
    let mut costs = [Vec::new(), Vec::new()];
    for size in [100, 5_000] {
        let (_folder, mut store, key) = store_with_session("commands").await;
        let items = seed_history(&mut store, &key, 100).await;
        let mut events = Vec::new();
        for _ in 0..size {
            let request = store.ids().mint_text(AT_MS);
            events.push(command_event(&store, &request, queued_command(1)));
            events.push(command_event(
                &store,
                &request,
                crate::CommandEvent::Claimed {
                    turn_id: None,
                    admission_id: "claim".into(),
                },
            ));
        }
        save_commands(&mut store, &key, events).await;
        let pin = 206 + size * 2;
        costs[0].push(measure_reads(&mut store, &key, &items, pin, &[]).await);
        let events = (1..=2)
            .map(|order| {
                command_event(&store, &store.ids().mint_text(AT_MS), queued_command(order))
            })
            .collect();
        save_commands(&mut store, &key, events).await;
        let expected = store
            .rebuild_waiting_prompts_from_log(&key)
            .await
            .expect("event oracle");
        assert_eq!(expected.len(), 2);
        costs[1].push(measure_reads(&mut store, &key, &items, pin + 2, &expected).await);
    }
    for (waiting, pair) in [0, 2].into_iter().zip(costs) {
        eprintln!("settled 100/5000 waiting={waiting} VM steps: {pair:?}");
        for (small, large) in pair[0].iter().zip(&pair[1]) {
            assert!(*small > 0 && *large > 0 && *large < 2 * small, "{pair:?}");
        }
    }
}

async fn seed_pin(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    with_commands: bool,
) -> (u64, Vec<crate::WaitingEntry>) {
    let head = store
        .head(key)
        .await
        .expect("head")
        .expect("session")
        .newest_event_number;
    if !with_commands {
        return (head, Vec::new());
    }
    let waiting = crate::session_log_test_support::seed_waiting_prompt(store, key, head).await;
    (head + 4, vec![waiting])
}

async fn measure_reads(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    expected: &[crate::ItemAsOf],
    as_of: u64,
    waiting: &[crate::WaitingEntry],
) -> Vec<usize> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let history = store
        .head(key)
        .await
        .expect("head")
        .expect("session")
        .history_id;

    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    store
        .connection
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let entries = store
        .waiting_prompts_as_of(&history, as_of)
        .await
        .expect("waiting");
    let mut work = vec![steps.swap(0, Ordering::Relaxed)];
    assert_eq!(entries, waiting);
    let end = expected.last().expect("nonempty").place;
    let past_end = PlaceWindow::Newer {
        after: end,
        limit: 64,
    };
    for window in COST_WINDOWS.into_iter().chain([past_end]) {
        // Keep the standalone item cost as a guard against a regression masked by the total.
        // The page's store work includes admission and the waiting list at the same cut.
        let head = store.head(key).await.expect("head").expect("session");
        assert_eq!(head.history_id, history);
        assert!(head.newest_event_number >= as_of);
        let entries = store
            .waiting_prompts_as_of(&head.history_id, as_of)
            .await
            .expect("waiting");
        let before_items = steps.load(Ordering::Relaxed);
        let page = store
            .items_as_of(&head.history_id, as_of, window)
            .await
            .expect("page");
        let total = steps.swap(0, Ordering::Relaxed);
        work.extend([total - before_items, total]);
        assert_eq!(entries, waiting);
        let wanted: Vec<_> = match window {
            PlaceWindow::Older { before: None, .. } => expected.iter().rev().take(64).collect(),
            PlaceWindow::Older {
                before: Some(_), ..
            } => expected.iter().take(64).rev().collect(),
            PlaceWindow::Newer { after, .. } => expected
                .iter()
                .filter(|item| item.place > after)
                .take(64)
                .collect(),
        };
        assert_eq!(page.iter().collect::<Vec<_>>(), wanted);
    }
    for target in [expected.first(), expected.last(), None] {
        let id = target.map_or("absent", |read| read.item.id.as_str());
        let answer = store.item_as_of(&history, id, as_of).await.expect("point");
        work.push(steps.swap(0, Ordering::Relaxed));
        assert_eq!(answer.as_ref(), target);
    }
    store
        .connection
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
    work
}
