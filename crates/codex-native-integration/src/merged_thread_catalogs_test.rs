use super::{MergedThreadCatalogs, Position, ThreadFolder, merge_pages};
use crate::{
    StoredThreadCursor, StoredThreadProvider, StoredThreadQuery, StoredThreadRoot,
    StoredThreadSort, StoredThreadSource,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{collections::BTreeSet, path::Path};

/// A thread as the model sees it: the order of the list is the order of this tuple.
type Listed = (std::cmp::Reverse<Option<i64>>, std::cmp::Reverse<String>);

fn listed(time: Option<i64>, id: &str) -> Listed {
    (std::cmp::Reverse(time), std::cmp::Reverse(id.to_owned()))
}

/// What one folder answers for a cursor: its first threads after it.
fn folder_page(folder: &BTreeSet<Listed>, after: Option<&Listed>, page_size: usize) -> Vec<Listed> {
    folder
        .iter()
        .filter(|thread| after.is_none_or(|after| *thread > after))
        .take(page_size)
        .cloned()
        .collect()
}

fn draw_thread(case: &hegel::TestCase, next: &mut usize) -> Listed {
    // Few times, so that equal ones are common. Every thread has an id of its own.
    let time = case.draw(gs::optional(
        gs::integers::<i64>().min_value(0).max_value(3),
    ));
    let shuffled = case.draw(gs::integers::<u8>());
    *next += 1;
    listed(time, &format!("{shuffled:03}-{next:03}"))
}

fn history(case: &hegel::TestCase, reach: &mut ReachTracker) {
    let folder_count = case.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let page_size = case.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let mut next = 0;
    let mut folders = vec![BTreeSet::new(); folder_count];
    for folder in &mut folders {
        for _ in 0..case.draw(gs::integers::<usize>().min_value(0).max_value(6)) {
            folder.insert(draw_thread(case, &mut next));
        }
    }
    // A copied folder has the same thread at the same place.
    let copied = folder_count > 1 && case.draw(gs::booleans());
    if copied && let Some(thread) = folders[0].first().cloned() {
        folders[1].insert(thread);
        reach.mark("one thread in two folders");
    }
    let at_start: BTreeSet<Listed> = folders.iter().flatten().cloned().collect();

    let mut shown: Vec<Listed> = Vec::new();
    loop {
        let pages: Vec<Vec<(usize, Listed)>> = folders
            .iter()
            .enumerate()
            .map(|(index, folder)| {
                folder_page(folder, shown.last(), page_size)
                    .into_iter()
                    .map(|thread| (index, thread))
                    .collect()
            })
            .collect();
        let (page, has_more) = merge_pages(pages, page_size, |(folder, thread)| Position {
            time: thread.0.0,
            id: &thread.1.0,
            folder: if *folder == 0 {
                ThreadFolder::Owner
            } else {
                ThreadFolder::Account(folder - 1)
            },
        });
        assert!(page.len() <= page_size);
        for (folder, thread) in &page {
            // The first folder that has it is the one it is listed for.
            assert_eq!(
                folders.iter().position(|has| has.contains(thread)),
                Some(*folder)
            );
        }
        if let (Some(last), Some((_, first))) = (shown.last(), page.first())
            && last.0 == first.0
        {
            reach.mark("equal times on both sides of a page boundary");
        }
        shown.extend(page.into_iter().map(|(_, thread)| thread));
        let rest = folders
            .iter()
            .flatten()
            .any(|thread| shown.last().is_none_or(|last| thread > last));
        assert!(has_more || !rest, "threads are left and the list ends");
        if !has_more {
            break;
        }
        if page_size == 1 {
            reach.mark("a page of one thread");
        }
        // Another program goes on writing. New threads can stand anywhere in the order.
        if case.draw(gs::booleans()) && next < 60 {
            let folder = case.draw(gs::integers::<usize>().max_value(folder_count - 1));
            folders[folder].insert(draw_thread(case, &mut next));
            reach.mark("a thread added between pages");
        }
    }

    // In order, and nothing twice.
    assert!(shown.is_sorted_by(|left, right| left < right), "{shown:?}");
    let shown: BTreeSet<Listed> = shown.into_iter().collect();
    assert!(at_start.is_subset(&shown), "a thread was lost");
    if folders.iter().any(BTreeSet::is_empty) {
        reach.mark("an empty folder");
    }
    if at_start.iter().any(|thread| thread.0.0.is_none()) {
        reach.mark("a thread without a time");
    }
}

#[test]
fn generated_folders_give_every_thread_once_and_in_order() {
    let mut reach = ReachTracker::new(&[
        "one thread in two folders",
        "equal times on both sides of a page boundary",
        "a page of one thread",
        "a thread added between pages",
        "an empty folder",
        "a thread without a time",
    ]);
    hegel::Hegel::new(|case| history(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(1_500))
        .run();
    reach.assert_all_reached();
}

async fn store(home: &Path, threads: &[(&str, Option<i64>)]) -> SqliteConnection {
    let mut database = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(home.join("state_5.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, archived INTEGER, rollout_path TEXT,
          cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT,
          thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT,
          preview TEXT, first_user_message TEXT, created_at_ms INTEGER, updated_at_ms INTEGER);
         CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);",
    )
    .execute(&mut database)
    .await
    .unwrap();
    for (id, updated) in threads {
        sqlx::query("INSERT INTO threads (id, archived, updated_at_ms) VALUES (?, 0, ?)")
            .bind(id)
            .bind(updated)
            .execute(&mut database)
            .await
            .unwrap();
    }
    database
}

fn all(page_size: usize) -> StoredThreadQuery {
    StoredThreadQuery {
        root: StoredThreadRoot::Any,
        provider: StoredThreadProvider::Any,
        source: StoredThreadSource::All,
        sort: StoredThreadSort::Updated,
        page_size,
        cursor: None,
        query: None,
    }
}

async fn walk(
    catalogues: &mut MergedThreadCatalogs,
    page_size: usize,
) -> Vec<(String, ThreadFolder)> {
    let mut query = all(page_size);
    let mut shown = Vec::new();
    loop {
        let page = catalogues.read_page(&query).await.unwrap();
        for thread in page.threads {
            shown.push((thread.position.session_id.clone(), thread.folder));
            query.cursor = Some(StoredThreadCursor {
                sort_value: thread.position.sort_value,
                session_id: thread.position.session_id,
            });
        }
        if !page.has_more {
            return shown;
        }
    }
}

#[tokio::test]
async fn real_folders_are_one_list_and_one_without_a_catalogue_is_no_gap() {
    let homes = [(); 4].map(|()| tempfile::tempdir().unwrap());
    let [owner, first, second, never_used] = &homes;
    for (home, threads) in [
        (owner, &[("a", Some(30)), ("d", Some(10)), ("g", None)][..]),
        (first, &[("b", Some(30)), ("f", Some(5))][..]),
        (second, &[("c", Some(20)), ("e", Some(10))][..]),
    ] {
        store(home.path(), threads).await.close().await.unwrap();
    }
    let accounts = [first, never_used, second].map(|home| home.path().to_owned());

    for page_size in [1, 2, 100] {
        let mut catalogues = MergedThreadCatalogs::open(owner.path(), &accounts)
            .await
            .unwrap();
        let shown = walk(&mut catalogues, page_size).await;
        let folders = [
            ("b", ThreadFolder::Account(0)),
            ("a", ThreadFolder::Owner),
            ("c", ThreadFolder::Account(2)),
            ("e", ThreadFolder::Account(2)),
            ("d", ThreadFolder::Owner),
            ("f", ThreadFolder::Account(0)),
            ("g", ThreadFolder::Owner),
        ];
        assert_eq!(shown, folders.map(|(id, folder)| (id.to_owned(), folder)));
        assert!(!catalogues.is_incomplete());
        catalogues.close().await;
    }
}

#[tokio::test]
async fn an_account_that_cannot_be_read_is_reported_and_hides_nothing_else() {
    let homes = [(); 4].map(|()| tempfile::tempdir().unwrap());
    let [owner, readable, broken, busy] = &homes;
    for (home, thread) in [(owner, "owners"), (readable, "readable")] {
        let threads = [(thread, Some(1))];
        store(home.path(), &threads).await.close().await.unwrap();
    }
    std::fs::write(broken.path().join("state_5.sqlite"), "not a database").unwrap();
    let mut writer = store(busy.path(), &[("busy", Some(1))]).await;
    sqlx::raw_sql("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE")
        .execute(&mut writer)
        .await
        .unwrap();

    for unreadable in [broken, busy] {
        let accounts = [unreadable, readable].map(|home| home.path().to_owned());
        let mut catalogues = MergedThreadCatalogs::open(owner.path(), &accounts)
            .await
            .unwrap();
        let shown = walk(&mut catalogues, 1).await;
        let expected = [
            ("readable".to_owned(), ThreadFolder::Account(1)),
            ("owners".to_owned(), ThreadFolder::Owner),
        ];
        assert_eq!(shown, expected);
        assert!(catalogues.is_incomplete());
        catalogues.close().await;
    }

    // The owner's own catalogue is the list's base, as before there were accounts.
    let accounts = [readable.path().to_owned()];
    let unreadable = match MergedThreadCatalogs::open(broken.path(), &accounts).await {
        Err(_) => true,
        Ok(mut catalogues) => catalogues.read_page(&all(10)).await.is_err(),
    };
    assert!(unreadable);
}

#[tokio::test]
async fn the_accounts_are_listed_also_when_the_owner_never_ran_codex() {
    let homes = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let [never_used, account] = &homes;
    let threads = [("managed", Some(1))];
    let stored = store(account.path(), &threads).await;
    stored.close().await.unwrap();
    let accounts = [account.path().to_owned()];
    let mut catalogues = MergedThreadCatalogs::open(never_used.path(), &accounts)
        .await
        .unwrap();
    let shown = walk(&mut catalogues, 10).await;
    assert_eq!(shown, [("managed".to_owned(), ThreadFolder::Account(0))]);
    assert!(!catalogues.is_incomplete());
    catalogues.close().await;

    // Without accounts a missing catalogue is still an error.
    let alone = MergedThreadCatalogs::open(never_used.path(), &[]).await;
    assert!(alone.is_err());
}
