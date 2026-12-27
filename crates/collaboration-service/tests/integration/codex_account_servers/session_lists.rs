//! `sessions_list` over the owner's own folder and those of two accounts.
use super::*;
use collaboration_client::CollaborationClient;
use collaboration_protocol::{NativeSessionListParams, NativeSessionListResult, NativeSessionView};
use serde_json::json;

fn list(view: NativeSessionView, include_empty_sessions: bool) -> NativeSessionListParams {
    serde_json::from_value(json!({
        "endpoint": session("any").endpoint, "view": view, "scope": {"kind":"any"},
        "source": "interactive", "includeEmptySessions": include_empty_sessions, "pageSize": 1
    }))
    .unwrap()
}

fn ids(page: &NativeSessionListResult) -> Vec<String> {
    let sessions = page.sessions.iter();
    sessions
        .map(|session| String::from(session.target.session_id.clone()))
        .collect()
}

/// Every page of the list, in order.
async fn walk(
    client: &CollaborationClient,
    mut request: NativeSessionListParams,
) -> Vec<NativeSessionListResult> {
    let mut pages = Vec::new();
    loop {
        let page = client.list_sessions(request.clone()).await.unwrap();
        request.cursor = page.next_cursor.clone();
        pages.push(page);
        if request.cursor.is_none() {
            return pages;
        }
    }
}

fn serve(rig: &Rig) -> crate::served_api::ServedApi {
    let application = ApplicationFixture::new(SERVICE, SERVICE)
        .unwrap()
        .with_endpoints(vec![rig.description.clone()])
        .unwrap()
        .with_codex_servers(rig.servers.clone());
    crate::served_api::ServedApi::start(application).unwrap()
}

/// Two have the same time, and one that the request leaves out stands at a page boundary.
#[tokio::test]
async fn the_stored_view_is_one_order_over_three_folders_across_pages() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let served = serve(&rig);
    let client = served.client("lists").await.unwrap();
    rig.shared.store_listed_thread("d", 30, "hello").await;
    rig.shared.store_listed_thread("a", 10, "hello").await;
    // The second account was never used: it has no catalogue, and that is no gap.
    first.codex.store_listed_thread("e", 30, "hello").await;
    first.codex.store_listed_thread("empty", 25, "").await;
    first.codex.store_listed_thread("b", 20, "hello").await;
    let pages = walk(&client, list(NativeSessionView::Stored, false)).await;
    let listed: Vec<String> = pages.iter().flat_map(ids).collect();
    assert_eq!(listed, ["e", "d", "b", "a"]);
    assert!(pages.iter().all(|page| !page.incomplete));

    second.codex.break_catalogue();
    let pages = walk(&client, list(NativeSessionView::Stored, false)).await;
    let listed: Vec<String> = pages.iter().flat_map(ids).collect();
    assert_eq!(listed, ["e", "d", "b", "a"]);
    assert!(pages.iter().all(|page| page.incomplete));
    assert_eq!((first.starts(), second.starts()), (0, 0));
    let folders = client.codex_account_folders().await.unwrap().unwrap();
    let homes: Vec<_> = folders
        .accounts
        .iter()
        .map(|folder| folder.codex_home.as_path())
        .collect();
    assert_eq!(homes, [first.codex.home(), second.codex.home()]);
    assert!(folders.accounts.iter().all(|folder| folder.label == "work"));
    drop(client);
    served.stop().await.unwrap();
}

#[tokio::test]
async fn the_loaded_view_asks_the_shared_server_and_then_each_running_one() {
    let rig = Rig::new().await;
    let [first, second] = &rig.accounts.0;
    let served = serve(&rig);
    let client = served.client("lists").await.unwrap();
    for (codex, threads) in [
        (&rig.shared, &["owned-one", "owned-two"][..]),
        (&first.codex, &["first-one", "first-two"]),
        (&second.codex, &["second-one"]),
    ] {
        for thread in threads {
            codex.load(thread);
        }
    }
    let loaded = list(NativeSessionView::Loaded, true);
    let pages = walk(&client, loaded.clone()).await;
    let listed: Vec<String> = pages.iter().flat_map(ids).collect();
    // Both accounts' servers are stopped, so nothing is loaded there.
    assert_eq!(listed, ["owned-one", "owned-two"]);

    for account in [second, first] {
        let target = rig.save(&thread(), Some(account)).await;
        let started = chosen(&rig, &target, CodexBackendUse::Dispatch).await;
        started.unwrap();
    }
    let pages = walk(&client, loaded.clone()).await;
    let listed: Vec<String> = pages.iter().flat_map(ids).collect();
    // The accounts come in the order of their ids, whichever was started first.
    let mut accounts = [
        (first.id, ["first-one", "first-two"].as_slice()),
        (second.id, &["second-one"]),
    ];
    accounts.sort_by_key(|(id, _)| *id);
    let mut expected = vec!["owned-one", "owned-two"];
    expected.extend(
        accounts
            .iter()
            .flat_map(|(_, threads)| threads.iter().copied()),
    );
    assert_eq!(listed, expected);
    let endpoint = Some(rig.shared.generation());
    assert!(pages.iter().all(|page| page.generation == endpoint));

    // A server that ends between two pages has nothing loaded, and the list goes on.
    let mut request = loaded;
    let mut listed = Vec::new();
    loop {
        let page = client.list_sessions(request.clone()).await.unwrap();
        listed.extend(ids(&page));
        if listed.last().is_some_and(|last| last == "first-one") {
            first.codex.backend.gate.retire().unwrap();
        }
        let Some(next) = page.next_cursor else {
            break;
        };
        request.cursor = Some(next);
    }
    expected.retain(|thread| *thread != "first-two");
    assert_eq!(listed, expected);
    drop(client);
    served.stop().await.unwrap();
}

/// Its threads may have changed, so the pages say that some can be missing. The accounts
/// after it are still listed. The owner's own server ends the list, as it always did.
#[tokio::test]
async fn a_server_that_was_started_again_between_two_pages_ends_only_its_own_part() {
    let rig = Rig::new().await;
    let served = serve(&rig);
    let client = served.client("lists").await.unwrap();
    let mut accounts: Vec<_> = rig.accounts.0.iter().collect();
    accounts.sort_by_key(|account| account.id);
    let [restarted, following] = accounts.as_slice() else {
        panic!("the rig has two accounts");
    };
    for (codex, threads) in [
        (&rig.shared, &["owned-one", "owned-two"][..]),
        (&restarted.codex, &["restarted-one", "restarted-two"]),
        (&following.codex, &["following"]),
    ] {
        for thread in threads {
            codex.load(thread);
        }
    }
    for account in [restarted, following] {
        let target = rig.save(&thread(), Some(account)).await;
        let started = chosen(&rig, &target, CodexBackendUse::Dispatch).await;
        started.unwrap();
    }
    let mut request = list(NativeSessionView::Loaded, true);
    let mut listed = Vec::new();
    loop {
        let page = client.list_sessions(request.clone()).await.unwrap();
        listed.extend(ids(&page));
        let last = listed.last().map(String::as_str);
        assert_eq!(page.incomplete, last == Some("following"));
        if last == Some("restarted-one") {
            rig.restart(&restarted.codex);
        }
        let Some(next) = page.next_cursor else {
            break;
        };
        request.cursor = Some(next);
    }
    assert_eq!(
        listed,
        ["owned-one", "owned-two", "restarted-one", "following"]
    );

    let mut request = list(NativeSessionView::Loaded, true);
    request.cursor = client
        .list_sessions(request.clone())
        .await
        .unwrap()
        .next_cursor;
    rig.restart(&rig.shared);
    assert!(client.list_sessions(request).await.is_err());
    drop(client);
    served.stop().await.unwrap();
}
