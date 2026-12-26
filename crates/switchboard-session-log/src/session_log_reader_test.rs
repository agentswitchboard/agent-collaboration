//! Only the store can examine the private pool and instrument its SQLite workers.
use super::SessionLogReader;
use crate::{
    PlaceWindow, SessionLogEventPayload,
    session_log_test_support::{assistant_message, event, save_commands, store_with_session},
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn four_readers_cannot_write_or_starve_the_release_check() {
    let (_root, mut store, key) = store_with_session("limited").await;
    let reader = SessionLogReader::open(&store).await.unwrap();
    let mut leases = Vec::new();
    for _ in 0..4 {
        let mut connection = reader.acquire().await.unwrap();
        let err = sqlx::query("DELETE FROM session_headers")
            .execute(&mut *connection)
            .await
            .unwrap_err();
        assert_eq!(
            err.as_database_error().unwrap().code().as_deref(),
            Some("8")
        );
        leases.push(connection);
    }
    assert!(reader.pool.try_acquire().is_none());
    assert_eq!(
        reader.release_head(&key).await.unwrap(),
        store.head(&key).await.unwrap()
    );
    let fifth = reader.saved_head(&key);
    tokio::pin!(fifth);
    tokio::select! {
        biased;
        result=&mut fifth=>panic!("fifth call did not queue: {result:?}"),
        ()=tokio::task::yield_now()=>{}
    }
    drop(leases);
    assert_eq!(fifth.await.unwrap(), store.head(&key).await.unwrap());
    reader.close().await;
}

#[tokio::test]
async fn capture_and_page_do_fixed_work_and_only_the_baseline_scales_with_items() {
    for newest_at_end in [false, true] {
        compare_work(newest_at_end).await;
    }
}

async fn compare_work(newest_at_end: bool) {
    let mut costs = Vec::new();
    for count in [100_u64, 5000] {
        let (_root, mut store, key) = store_with_session("cost").await;
        // Keep the newest ten items at the same end of the item-id index at both sizes.
        let events = (1..=count)
            .map(|place| {
                let id = if newest_at_end { place } else { count - place };
                event(
                    &store,
                    SessionLogEventPayload::ItemFinished {
                        item: assistant_message(&format!("item-{id:04}"), place, "body"),
                    },
                )
            })
            .collect();
        save_commands(&mut store, &key, events).await;
        let reader = SessionLogReader::open(&store).await.unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        // Keep the other three connections checked out. Every measurement now
        // uses the same SQLite worker as the admission read, with schema loaded.
        let mut other_readers = Vec::new();
        for _ in 0..3 {
            other_readers.push(reader.acquire().await.unwrap());
        }
        assert_eq!(
            reader
                .saved_head(&key)
                .await
                .unwrap()
                .unwrap()
                .newest_event_number,
            count
        );
        let mut lease = reader.acquire().await.unwrap();
        let counter = steps.clone();
        lease
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });
        drop(lease);
        let position = reader.capture_position(&key).await.unwrap().unwrap();
        assert_eq!(position.cut.event_number, count);
        let capture = steps.swap(0, Ordering::Relaxed);
        let page = reader
            .items_as_of(
                &position.history_id,
                position.cut,
                PlaceWindow::Older {
                    before: None,
                    limit: 10,
                },
            )
            .await
            .unwrap();
        let page_work = steps.swap(0, Ordering::Relaxed);
        assert_eq!(
            page.iter().map(|row| row.place).collect::<Vec<_>>(),
            (count - 9..=count).rev().collect::<Vec<_>>()
        );
        let all = reader
            .items_as_of(
                &position.history_id,
                position.cut,
                PlaceWindow::Newer {
                    after: 0,
                    limit: u32::MAX,
                },
            )
            .await
            .unwrap();
        let baseline = steps.load(Ordering::Relaxed);
        assert_eq!(u64::try_from(all.len()).unwrap(), count);
        costs.push((capture, page_work, baseline));
        drop(other_readers);
        reader.close().await;
    }
    eprintln!(
        "newest_at_end={newest_at_end} 100/5000 SQLite steps (capture, page, baseline): {costs:?}"
    );
    let [small, large] = costs.as_slice() else {
        panic!("two sizes")
    };
    assert!(small.0 > 0 && small.1 > 0 && small.2 > 0);
    assert!(large.0 > 0 && large.1 > 0 && large.2 > 0);
    assert!(large.0 <= small.0 && large.1 <= small.1);
    assert!(large.2 <= 50 * small.2);
}

#[tokio::test]
async fn opening_a_reader_cannot_create_a_missing_log() {
    let (root, mut store, _) = store_with_session("missing").await;
    let missing = root.path().join("absent.sqlite");
    store.connection.path = missing.clone();
    assert!(matches!(
        SessionLogReader::open(&store).await,
        Err(crate::SessionLogStoreError::Store { .. })
    ));
    assert!(!missing.exists());
}
