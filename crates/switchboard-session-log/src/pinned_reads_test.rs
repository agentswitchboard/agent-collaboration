use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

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

// PageCut fetches one extra row for a 64-item page.
const COST_WINDOWS: [PlaceWindow; 3] = [
    PlaceWindow::Older {
        before: None,
        limit: 65,
    },
    PlaceWindow::Older {
        before: Some(65),
        limit: 65,
    },
    PlaceWindow::Newer {
        after: 1,
        limit: 65,
    },
];

fn check_plan(rows: &[sqlx::sqlite::SqliteRow], seeks: &[&str]) {
    use sqlx::Row;
    let details: Vec<String> = rows.iter().map(|row| row.get("detail")).collect();
    eprintln!("{details:#?}");
    assert!(
        details
            .iter()
            .all(|line| !line.contains("SCAN ") && !line.contains("TEMP B-TREE"))
    );
    for seek in seeks {
        assert!(
            details.iter().any(|line| line.contains(seek)),
            "missing {seek} in {details:?}"
        );
    }
}

#[tokio::test]
async fn pinned_queries_seek_the_latest_event_by_history_and_item() {
    let (_folder, mut store, key) = store_with_session("plans").await;
    let head = store.head(&key).await.expect("head").expect("session");
    let history = head.history_id;
    let explain = |sql: &str| sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")));
    for (name, at) in [("newest page", 5_000_i64), ("middle baseline", 2_500)] {
        let plan = explain(super::TURN_AT_CUT)
            .bind(history.as_str())
            .bind(at)
            .fetch_all(store.connection.get().await.expect("writer connection"))
            .await
            .expect("turn plan");
        eprintln!("turn at {name}");
        check_plan(
            &plan,
            &["session_events_by_turn_boundary (history_id=? AND event_number"],
        );
    }
    let head_plan = explain(crate::session_log_store::HEAD_SQL)
        .bind(key.as_str())
        .fetch_all(store.connection.get().await.expect("writer connection"))
        .await
        .expect("head plan");
    check_plan(
        &head_plan,
        &[
            "sqlite_autoindex_session_headers_2 (session_key=?)",
            "sqlite_autoindex_session_histories_1 (history_id=?)",
        ],
    );
    let waiting_plan = explain(crate::command_store::CAPTURE_WAITING_SQL)
        .bind(&head.session_log_id)
        .bind(history.as_str())
        .bind(i64::try_from(crate::MAX_WAITING_ENTRIES + 1).expect("limit"))
        .fetch_all(store.connection.get().await.expect("writer connection"))
        .await
        .expect("waiting plan");
    check_plan(
        &waiting_plan,
        &[
            "session_waiting_prompts_by_order (session_log_id=?)",
            "sqlite_autoindex_session_events_1 (event_id=?)",
        ],
    );
    for window in COST_WINDOWS {
        let super::PageStatement {
            sql,
            after,
            through,
            limit,
        } = super::page_statement(window, 100).expect("window");
        let plan = explain(&sql)
            .bind(history.as_str())
            .bind(after)
            .bind(through)
            .bind(206_i64)
            .bind(i64::from(limit))
            .fetch_all(store.connection.get().await.expect("writer connection"))
            .await
            .expect("page plan");
        eprintln!("{window:?}");
        check_plan(
            &plan,
            &[
                "SEARCH latest USING INDEX session_events_by_item (history_id=? AND item_id=? AND event_number",
                "SEARCH items USING INDEX session_items_by_place (history_id=? AND place>? AND place<?)",
            ],
        );
    }
    let plan = explain(&super::item_statement())
        .bind(history.as_str())
        .bind("reply-1")
        .bind(206_i64)
        .fetch_all(store.connection.get().await.expect("writer connection"))
        .await
        .expect("point plan");
    check_plan(
        &plan,
        &[
            "SEARCH events USING INDEX session_events_by_item (history_id=? AND item_id=? AND event_number",
        ],
    );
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
        matching.push(measure_reads(&mut store, &key, &expected, pin, &waiting, 0).await);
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
        unrelated.push(measure_reads(&mut store, &other, &fixed, pin, &waiting, 0).await);

        // Keep N and its answers fixed while this history gains items after the pin.
        let (_pinned_folder, mut store, other) = store_with_session("pinned").await;
        let fixed = seed_history(&mut store, &other, 100).await;
        let (pin, waiting) = seed_pin(&mut store, &other, with_commands).await;
        later.push(measure_reads(&mut store, &other, &fixed, pin, &waiting, size).await);
    }
    for (name, costs) in [
        ("matching", matching),
        ("unrelated", unrelated),
        ("after pin", later),
    ] {
        check_costs(&format!("commands={with_commands} {name}"), &costs);
    }
}

fn check_costs(name: &str, costs: &[Vec<usize>]) {
    eprintln!(
        "{name} 100/5000 VM steps [capture, newest items/page, oldest items/page, newer items/page, past end page, early, late, miss]: {costs:?}"
    );
    let [small, large] = costs else {
        panic!("expected two sizes")
    };
    assert_eq!((small.len(), large.len()), (11, 11));
    for (small, large) in small.iter().zip(large) {
        assert!(
            *small > 0 && *large > 0 && *large < 2 * small,
            "{name} VM steps: {costs:?}"
        );
    }
}

#[tokio::test]
async fn settled_commands_do_not_increase_page_work_at_a_fixed_waiting_count() {
    use crate::session_log_test_support::{command_event, queued_command, save_commands};
    let mut costs = [Vec::new(), Vec::new(), Vec::new()];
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
        costs[0].push(measure_reads(&mut store, &key, &items, pin, &[], 0).await);
        for (slot, orders) in [(1, 1..=2), (2, 3..=32)] {
            let count = *orders.end();
            let events = orders
                .map(|order| {
                    command_event(&store, &store.ids().mint_text(AT_MS), queued_command(order))
                })
                .collect();
            save_commands(&mut store, &key, events).await;
            let expected = store
                .rebuild_waiting_prompts_from_log(&key)
                .await
                .expect("event oracle");
            assert_eq!(
                expected.len(),
                usize::try_from(count).expect("waiting count")
            );
            costs[slot].push(
                measure_reads(
                    &mut store,
                    &key,
                    &items,
                    pin + u64::from(count),
                    &expected,
                    0,
                )
                .await,
            );
        }
    }
    for (waiting, pair) in [0, 2, 32].into_iter().zip(costs) {
        check_costs(&format!("settled waiting={waiting}"), &pair);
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

async fn append_items(store: &mut SessionLogStore, key: &SessionLogKey, after: u64, count: u64) {
    let events = (after + 1..=after + count)
        .map(|place| {
            event(
                store,
                SessionLogEventPayload::ItemFinished {
                    item: assistant_message(&format!("later-{place}"), place, "after pin"),
                },
            )
        })
        .collect();
    let result = store
        .commit_group(
            &[SessionLogGroupMember::Events {
                session_key: key.clone(),
                events,
            }],
            AT_MS,
        )
        .await
        .expect("later writes");
    assert!(
        matches!(result.as_slice(), [crate::SessionLogMemberOutcome::EventsSaved {events,..}] if u64::try_from(events.len()) == Ok(count))
    );
}

async fn count_steps(store: &mut SessionLogStore) -> Arc<AtomicUsize> {
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&steps);
    store
        .connection
        .get()
        .await
        .expect("writer connection")
        .lock_handle()
        .await
        .expect("handle")
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    steps
}

async fn stop_counting(store: &mut SessionLogStore) {
    store
        .connection
        .get()
        .await
        .expect("writer connection")
        .lock_handle()
        .await
        .expect("handle")
        .remove_progress_handler();
}

async fn measure_reads(
    store: &mut SessionLogStore,
    key: &SessionLogKey,
    expected: &[crate::ItemAsOf],
    as_of: u64,
    waiting: &[crate::WaitingEntry],
    added_after_pin: u64,
) -> Vec<usize> {
    let end = expected.last().expect("nonempty").place;
    let steps = count_steps(store).await;
    let head = store.head(key).await.expect("admission").expect("session");
    let admission = steps.swap(0, Ordering::Relaxed);
    let pin = store
        .capture_position(key)
        .await
        .expect("capture")
        .expect("session");
    let capture = steps.swap(0, Ordering::Relaxed);
    stop_counting(store).await;
    assert_eq!(pin.history_id, head.history_id);
    assert_eq!(pin.cut.event_number, as_of);
    assert_eq!(pin.cut.last_item_place, end);
    assert_eq!(pin.waiting, waiting);
    if added_after_pin > 0 {
        append_items(store, key, end, added_after_pin).await;
    }

    let steps = count_steps(store).await;
    let mut work = vec![capture];
    let past_end = PlaceWindow::Newer {
        after: end,
        limit: 65,
    };
    for window in COST_WINDOWS.into_iter().chain([past_end]) {
        // Only the newest page captures. Each continuation still pays for admission.
        let before_items = if matches!(window, PlaceWindow::Older { before: None, .. }) {
            admission + capture
        } else {
            let current = store.head(key).await.expect("admission").expect("session");
            assert_eq!(current.history_id, pin.history_id);
            assert_eq!(current.newest_event_number, as_of + added_after_pin);
            steps.swap(0, Ordering::Relaxed)
        };
        if matches!(window, PlaceWindow::Older { before: None, .. }) {
            assert!(
                super::open_turn_as_of(
                    store.connection.get().await.expect("connection"),
                    &store.codec,
                    &pin.history_id,
                    pin.cut.event_number
                )
                .await
                .expect("turn")
                .is_none()
            );
        }
        let page = store
            .items_as_of(&pin.history_id, pin.cut, window)
            .await
            .expect("page");
        let item_steps = steps.swap(0, Ordering::Relaxed);
        let wanted: Vec<_> = match window {
            PlaceWindow::Older { before: None, .. } => expected.iter().rev().take(65).collect(),
            PlaceWindow::Older {
                before: Some(_), ..
            } => expected.iter().take(64).rev().collect(),
            PlaceWindow::Newer { after, .. } => expected
                .iter()
                .filter(|item| item.place > after)
                .take(65)
                .collect(),
        };
        assert_eq!(page.iter().collect::<Vec<_>>(), wanted);
        if window == past_end {
            assert_eq!(item_steps, 0, "no item query past the captured bound");
            let release = store.head(key).await.expect("release").expect("session");
            assert_eq!(release.workspace_id, head.workspace_id);
            work.push(before_items + steps.swap(0, Ordering::Relaxed));
            continue;
        }
        // PageCut::any_beyond checks the opposite edge on nonempty continuations.
        let opposite = match window {
            PlaceWindow::Older { before: None, .. } => None,
            PlaceWindow::Older {
                before: Some(_), ..
            } => Some((
                PlaceWindow::Newer {
                    after: 64,
                    limit: 1,
                },
                65,
            )),
            PlaceWindow::Newer { .. } => Some((
                PlaceWindow::Older {
                    before: Some(2),
                    limit: 1,
                },
                1,
            )),
        };
        if let Some((edge, place)) = opposite {
            let neighbor = store
                .items_as_of(&pin.history_id, pin.cut, edge)
                .await
                .expect("opposite edge");
            assert!(matches!(neighbor.as_slice(), [item] if item.place == place));
        }
        // ReleaseFence::hold_session rechecks the session binding before delivery.
        let release = store.head(key).await.expect("release").expect("session");
        assert_eq!(release.workspace_id, head.workspace_id);
        work.extend([
            item_steps,
            before_items + item_steps + steps.swap(0, Ordering::Relaxed),
        ]);
    }
    for target in [expected.first(), expected.last(), None] {
        let id = target.map_or("absent", |read| read.item.id.as_str());
        let answer = store
            .item_as_of(&pin.history_id, id, pin.cut.event_number)
            .await
            .expect("point");
        work.push(steps.swap(0, Ordering::Relaxed));
        assert_eq!(answer.as_ref(), target);
    }
    stop_counting(store).await;
    work
}

#[path = "follow_cost_test.rs"]
mod follow_cost;

#[path = "request_events_cost_test.rs"]
mod request_events_cost;

#[tokio::test]
async fn turn_boundary_seeks_and_writes_are_bounded() {
    use crate::{SessionLogEventPayload as E, TurnEndOutcome};
    let mut samples = Vec::new();
    for size in [100_u64, 5000] {
        let (_folder, mut store, key) = store_with_session("turns").await;
        let history = store
            .head(&key)
            .await
            .expect("head")
            .expect("session")
            .history_id;
        let mut events = Vec::new();
        for i in 0..size / 2 {
            let turn_id: switchboard_session_payloads::TurnId =
                format!("turn-{i}").parse().expect("turn");
            events.push(event(
                &store,
                E::TurnStarted {
                    turn_id: turn_id.clone(),
                },
            ));
            events.push(event(
                &store,
                E::TurnEnded {
                    turn_id,
                    outcome: TurnEndOutcome::Ended,
                },
            ));
        }
        crate::session_log_test_support::save_commands(&mut store, &key, events).await;
        let steps = count_steps(&mut store).await;
        let mut sample = Vec::new();
        for at in [0, size / 2 + 1, size - 1, size] {
            let turn = super::open_turn_as_of(
                store.connection.get().await.expect("db"),
                &store.codec,
                &history,
                at,
            )
            .await
            .expect("turn");
            sample.push(steps.swap(0, Ordering::Relaxed));
            assert_eq!(
                turn.map(|id| id.as_str().to_owned()),
                (at % 2 == 1).then(|| format!("turn-{}", at / 2))
            );
        }
        stop_counting(&mut store).await;
        samples.push(sample);
    }
    eprintln!("turn lookup VM steps [miss, middle, late open, newest closed] 100/5000 {samples:?}");
    for (small, large) in samples[0].iter().zip(&samples[1]) {
        assert!(*small > 0 && *large > 0 && *large < 2 * small);
    }

    let mut writes = Vec::new();
    for indexed in [false, true] {
        let migrations = sqlx::migrate::Migrator::with_migrations(
            crate::schema::MIGRATOR
                .iter()
                .filter(|m| indexed || m.version <= 20261226000003)
                .cloned()
                .collect(),
        );
        let folder = tempfile::tempdir().expect("directory");
        let mut store = SessionLogStore::open_with_migrator(
            &folder.path().join(crate::SESSION_LOG_FILE_NAME),
            &migrations,
        )
        .await
        .expect("open");
        let key = SessionLogKey::new("write-cost");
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
        let turn_id: switchboard_session_payloads::TurnId = "turn-1".parse().expect("turn");
        let mut counts = Vec::new();
        for payload in [
            E::TurnStarted {
                turn_id: turn_id.clone(),
            },
            E::ItemFinished {
                item: assistant_message("a", 1, "ok"),
            },
            E::TurnEnded {
                turn_id,
                outcome: TurnEndOutcome::Ended,
            },
        ] {
            let before: i64 = sqlx::query_scalar("SELECT total_changes()")
                .fetch_one(store.connection.get().await.expect("db"))
                .await
                .expect("before");
            let steps = count_steps(&mut store).await;
            commit(&mut store, &key, payload).await;
            stop_counting(&mut store).await;
            let after: i64 = sqlx::query_scalar("SELECT total_changes()")
                .fetch_one(store.connection.get().await.expect("db"))
                .await
                .expect("after");
            counts.push(after - before);
            eprintln!(
                "turn index={indexed} changed rows={} VM steps={}",
                after - before,
                steps.load(Ordering::Relaxed)
            );
        }
        assert!(counts.iter().all(|n| *n > 0));
        writes.push(counts);
    }
    assert_eq!(writes[0], writes[1]);
}
