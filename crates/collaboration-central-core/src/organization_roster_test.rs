use super::{OrganizationRosterError, OrganizationRosterStore};
use crate::registry_test_store::MemSqliteStore;
use central_link_protocol::organization_roster_rpc::OrganizationRosterCursor;
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, SyncTime};
use hegel::generators as gs;
use std::collections::BTreeSet;

struct FixedClock(i64);
impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0)
    }
}
fn organization(n: u8) -> OrganizationId {
    format!("019f0000-0000-7000-8000-{n:012x}")
        .try_into()
        .unwrap()
}

#[tokio::test]
async fn replays_preserve_timestamps_and_corrupt_lookahead_fails_the_entire_page() {
    let db = MemSqliteStore::open_registry().await;
    let clock = FixedClock(1000);
    let store = OrganizationRosterStore::new(&db, &clock);
    let id = organization(1);
    let limit = 1.try_into().unwrap();
    let empty = store.list_organization_ids_page(None, limit).await.unwrap();
    assert!(empty.organization_ids.is_empty() && empty.next_cursor.is_none());
    store.record_provisioned_organization(&id).await.unwrap();
    let timestamps = || {
        sqlx::query_as::<_, (String, String)>(
            "SELECT created_at,updated_at FROM organization_roster",
        )
        .fetch_one(&db.0)
    };
    let original = timestamps().await.unwrap();
    OrganizationRosterStore::new(&db, &FixedClock(2000))
        .record_provisioned_organization(&id)
        .await
        .unwrap();
    assert_eq!(timestamps().await.unwrap(), original);
    let last = store.list_organization_ids_page(None, limit).await.unwrap();
    assert_eq!(last.organization_ids, [id]);
    assert!(last.next_cursor.is_none());
    sqlx::query("INSERT INTO organization_roster VALUES('invalid','x','x')")
        .execute(&db.0)
        .await
        .unwrap();
    assert!(matches!(
        store.list_organization_ids_page(None, limit).await,
        Err(OrganizationRosterError::Store(StoreFailure::Corrupt { .. }))
    ));
}

#[test]
fn generated_roster_walks_match_the_ordered_set() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = BTreeSet::new();
    hegel::Hegel::new(|tc| {
        let size = tc.draw(gs::integers::<u8>().max_value(60));
        let limit = tc.draw(gs::integers::<u8>().min_value(1).max_value(25));
        let inserts: Vec<_> = (0..size)
            .map(|_| organization(tc.draw(gs::integers::<u8>().max_value(80))))
            .collect();
        let invalid = tc.draw(gs::integers::<u8>());
        runtime.block_on(async {
            let db = MemSqliteStore::open_registry().await;
            let clock = FixedClock(1000);
            let store = OrganizationRosterStore::new(&db, &clock);
            let mut oracle = BTreeSet::new();
            for id in inserts {
                store.record_provisioned_organization(&id).await.unwrap();
                if !oracle.insert(id) {
                    reached.insert("duplicate");
                }
            }
            for n in 0..=81 {
                let id = organization(n);
                assert_eq!(
                    store.organization_exists(&id).await.unwrap(),
                    oracle.contains(&id)
                );
            }
            for text in [
                format!("v2.{}", organization(invalid).as_str()),
                format!("v1.{invalid}"),
                "v1.019f0000-0000-4000-8000-000000000001".into(),
            ] {
                let bad = OrganizationRosterCursor::try_from(text).unwrap();
                assert!(matches!(
                    store
                        .list_organization_ids_page(Some(&bad), limit.try_into().unwrap())
                        .await,
                    Err(OrganizationRosterError::InvalidCursor)
                ));
            }
            let expected: Vec<_> = oracle.into_iter().collect();
            if expected.is_empty() {
                reached.insert("empty");
            }
            for width in [limit, 1, 25] {
                let mut cursor = None;
                let mut seen = Vec::new();
                let mut pages = 0;
                loop {
                    let page = store
                        .list_organization_ids_page(cursor.as_ref(), width.try_into().unwrap())
                        .await
                        .unwrap();
                    pages += 1;
                    assert!(page.organization_ids.len() <= usize::from(width));
                    assert!(!page.organization_ids.is_empty() || expected.is_empty());
                    seen.extend(page.organization_ids);
                    assert!(seen.len() <= expected.len());
                    assert_eq!(seen, expected[..seen.len()]);
                    assert_eq!(page.next_cursor.is_some(), seen.len() < expected.len());
                    if width == 25 && seen.len() >= 25 {
                        reached.insert("full");
                    }
                    if pages >= 3 {
                        reached.insert("multi");
                    }
                    if page.next_cursor.is_none() {
                        break;
                    }
                    assert_ne!(cursor, page.next_cursor);
                    cursor = page.next_cursor;
                }
                assert_eq!(seen, expected);
                if !seen.is_empty() {
                    reached.insert(if seen.len().is_multiple_of(usize::from(width)) {
                        "exact"
                    } else {
                        "partial"
                    });
                }
            }
        });
    })
    .settings(hegel::Settings::new().test_cases(64))
    .run();
    eprintln!("roster walk coverage {reached:?}");
    assert_eq!(
        reached,
        BTreeSet::from(["duplicate", "empty", "full", "multi", "exact", "partial"])
    );
}
