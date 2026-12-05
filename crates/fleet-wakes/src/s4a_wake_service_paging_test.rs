//! Hegel properties over real stored wake and delivery sets: following continuations lists
//! every row once, in strictly ascending UUIDv7 order, whatever order the rows were written
//! in and whatever page size the caller asks for.
use super::delivery_cases::seed_delivery;
use super::*;
use crate::s4a_delivery_machine::DeliveryState;
use crate::s4a_test_fixtures::{repeating, session};
use hegel::generators as gs;

fn wake_id(number: u16) -> WakeId {
    format!("019f0000-0000-7000-8000-0000000a{number:04x}")
        .parse()
        .unwrap()
}

/// A drawn permutation of `0..count`.
fn drawn_order(case: &hegel::TestCase, count: u16) -> Vec<u16> {
    let mut order: Vec<u16> = (0..count).collect();
    for index in (1..order.len()).rev() {
        let swap = case.draw(gs::integers::<usize>().min_value(0).max_value(index));
        order.swap(index, swap);
    }
    order
}

async fn store_wake(connection: &mut SqliteConnection, number: u16) {
    let mut wake = repeating("creator");
    wake.definition.wake_id = wake_id(number);
    wake.definition.message.target = session(&format!("target-{number}"));
    let mut tx = lent(connection);
    WakeRepository { tx: &mut tx }
        .insert_wake(&WakeRecord {
            wake,
            target_central_session_id: None,
            latest_change_id: format!("019f0000-0000-7000-8000-0000000e{number:04x}")
                .parse()
                .unwrap(),
            updated_at: "2026-12-02T10:00:00Z".parse().unwrap(),
        })
        .await
        .unwrap();
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[hegel::test]
fn wake_pages_list_every_wake_once_in_ascending_order(case: hegel::TestCase) {
    let count = case.draw(gs::integers::<u16>().min_value(0).max_value(12));
    let limit = case.draw(gs::integers::<u16>().min_value(1).max_value(5));
    let order = drawn_order(&case, count);
    runtime().block_on(async {
        let mut connection = store().await;
        for number in &order {
            store_wake(&mut connection, *number).await;
        }
        let mut ids = Ids(0);
        let mut listed = Vec::new();
        let mut after: Option<WakeId> = None;
        loop {
            let list = operation(json!({"kind": "list", "limit": limit, "afterWakeId": after}));
            let WakeAnswer::Listed {
                wakes,
                next_after_wake_id,
                ..
            } = answer(run(&mut connection, &mut ids, &owner(), list, at(1)).await)
            else {
                panic!("expected a page");
            };
            listed.extend(wakes.into_iter().map(|wake| wake.wake_id));
            match next_after_wake_id {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let expected: Vec<WakeId> = (0..count).map(wake_id).collect();
        assert_eq!(listed, expected);
    });
}

#[hegel::test]
fn delivery_pages_list_every_delivery_once_in_ascending_order(case: hegel::TestCase) {
    let count = case.draw(gs::integers::<u16>().min_value(0).max_value(10));
    let limit = case.draw(gs::integers::<u16>().min_value(1).max_value(4));
    let order = drawn_order(&case, count);
    runtime().block_on(async {
        let mut connection = store().await;
        store_wake(&mut connection, 1).await;
        for number in &order {
            seed_delivery(
                &mut connection,
                &wake_id(1),
                *number,
                DeliveryState::Pending { next_attempt: 1 },
                false,
            )
            .await;
        }
        let mut ids = Ids(0);
        let mut listed = Vec::new();
        let mut after: Option<DeliveryId> = None;
        loop {
            let list = operation(json!({
                "kind": "deliveryList", "wakeId": wake_id(1), "limit": limit,
                "afterDeliveryId": after,
            }));
            let WakeAnswer::DeliveriesListed {
                deliveries,
                next_after_delivery_id,
                ..
            } = answer(run(&mut connection, &mut ids, &owner(), list, at(1)).await)
            else {
                panic!("expected a page");
            };
            listed.extend(deliveries.into_iter().map(|delivery| delivery.delivery_id));
            match next_after_delivery_id {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let expected: Vec<DeliveryId> =
            (0..count).map(super::delivery_cases::delivery_id).collect();
        assert_eq!(listed, expected);
    });
}

/// A 4,096-byte session name made of control characters, which JSON writes six bytes each.
fn widest_session(number: u16) -> workspace_ids::SessionRef {
    let mut name = "\u{1}".repeat(4_090);
    name.push_str(&format!("{number:06}"));
    session(&name)
}

#[tokio::test]
async fn a_page_of_wide_wakes_stops_at_its_byte_budget_and_continues_through_every_wake() {
    // Arrange: fifty wakes whose creator and target names each take about 24 KiB of JSON, so
    // fifty together are far more than one link frame.
    let mut connection = store().await;
    for number in 0..50 {
        let mut wake = repeating("creator");
        wake.definition.wake_id = wake_id(number);
        wake.definition.creator = crate::s4a_wake_model::WakeCreator::Session {
            session: widest_session(1_000 + number),
        };
        wake.definition.message.target = widest_session(number);
        let mut tx = lent(&mut connection);
        WakeRepository { tx: &mut tx }
            .insert_wake(&WakeRecord {
                wake,
                target_central_session_id: None,
                latest_change_id: format!("019f0000-0000-7000-8000-0000000e{number:04x}")
                    .parse()
                    .unwrap(),
                updated_at: "2026-12-02T10:00:00Z".parse().unwrap(),
            })
            .await
            .unwrap();
    }

    // Act: follow the default-limit pages from the start.
    let mut ids = Ids(0);
    let (mut listed, mut pages) = (Vec::new(), Vec::new());
    let mut after: Option<WakeId> = None;
    loop {
        let list = operation(json!({"kind": "list", "afterWakeId": after}));
        let WakeAnswer::Listed {
            wakes,
            next_after_wake_id,
            ..
        } = answer(run(&mut connection, &mut ids, &owner(), list, at(1)).await)
        else {
            panic!("expected a page");
        };
        let bytes: usize = wakes
            .iter()
            .map(|wake| serde_json::to_vec(wake).unwrap().len() + 1)
            .sum();
        pages.push((wakes.len(), bytes));
        listed.extend(wakes.into_iter().map(|wake| wake.wake_id));
        match next_after_wake_id {
            Some(next) => after = Some(next),
            None => break,
        }
    }

    // Assert: the first page stops short of its limit at the byte budget, every page fits it,
    // and the continuations list every wake once, in order, ending without a cursor.
    let total: usize = pages.iter().map(|(_, bytes)| bytes).sum();
    assert!(
        total > 1024 * 1024,
        "the wakes must outgrow one link frame: {total}"
    );
    assert!(pages[0].0 < 50, "{pages:?}");
    assert!(
        pages
            .iter()
            .all(|(_, bytes)| *bytes <= workspace_model::s4a_wake_wire::MAX_WAKE_LIST_PAGE_BYTES),
        "{pages:?}"
    );
    assert_eq!(listed, (0..50).map(wake_id).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_session_lists_only_wakes_it_made_or_that_target_it_inside_its_filters() {
    let mut connection = store().await;
    for (number, name) in [(1, "alpha"), (2, "beta"), (3, "gamma")] {
        register(&mut connection, name, number).await;
    }
    let mut ids = Ids(0);
    let alpha = as_session("alpha");
    created_wake(
        run(
            &mut connection,
            &mut ids,
            &alpha,
            send(1, "beta", "check"),
            at(0),
        )
        .await,
    );
    created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("gamma"),
            send(2, "alpha", "check"),
            at(0),
        )
        .await,
    );
    let gamma_own = created_wake(
        run(
            &mut connection,
            &mut ids,
            &as_session("beta"),
            send(3, "gamma", "check"),
            at(0),
        )
        .await,
    );
    let all = json!({"kind": "list"});
    assert_eq!(listed(&mut connection, &alpha, all.clone()).await, 2);
    assert_eq!(listed(&mut connection, &owner(), all).await, 3);
    let to_beta = json!({"kind": "list", "target": target("beta")});
    assert_eq!(listed(&mut connection, &alpha, to_beta).await, 1);
    let pause = json!({"kind": "pause", "operationId": op_id(4), "wakeId": gamma_own});
    run(&mut connection, &mut ids, &owner(), operation(pause), at(1)).await;
    let paused = json!({"kind": "list", "state": "paused"});
    assert_eq!(listed(&mut connection, &owner(), paused.clone()).await, 1);
    assert_eq!(listed(&mut connection, &alpha, paused).await, 0);
}

async fn listed(connection: &mut SqliteConnection, caller: &WakeCaller, filter: Value) -> usize {
    let WakeAnswer::Listed { wakes, .. } =
        answer(run(connection, &mut Ids(100), caller, operation(filter), at(1)).await)
    else {
        panic!("expected a page");
    };
    wakes.len()
}
