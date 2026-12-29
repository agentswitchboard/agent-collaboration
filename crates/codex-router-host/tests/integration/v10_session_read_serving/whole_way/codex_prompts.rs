//! The installed Codex at several prompts to one session, each on a connection of its own. Codex
//! unloads a thread when nobody is connected to it for a while, and forgets its tool servers
//! (T-0317).
use super::*;
use codex_native_integration::NativeProtocolConnection;

/// Codex waits 60 seconds by itself. The way it goes is the same after one.
const SHORT_UNLOAD: &str = "thread_unload_delay_secs = 1\n";

/// The tool servers that a listing of Codex's tools names, each once and in order.
fn servers_in(listing: &str) -> Vec<String> {
    let names = listing.split(|sign: char| !sign.is_ascii_alphanumeric() && sign != '_');
    let servers: std::collections::BTreeSet<_> = names
        .filter_map(|name| {
            let (server, _) = name.strip_prefix("mcp__")?.split_once("__")?;
            Some(server.replace('_', "-"))
        })
        .collect();
    servers.into_iter().collect()
}

/// Until Codex itself says that the thread is not loaded any more.
async fn unloaded(watcher: &mut NativeProtocolConnection, thread: &str) {
    loop {
        let message = watcher.next_message().await.expect("Codex runs");
        if message["method"] == "thread/status/changed"
            && message["params"]["threadId"] == thread
            && message["params"]["status"]["type"] == "notLoaded"
        {
            return;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn a_codex_session_has_the_routers_tools_at_every_prompt() {
    let mut way = WholeWay::start(PlainSet::LeftOut).await;
    let settings = way.codex.home.join(".codex/config.toml");
    let persons = std::fs::read_to_string(&settings).expect("Codex's settings");
    std::fs::write(&settings, format!("{SHORT_UNLOAD}{persons}")).expect("a shorter wait");
    way.codex_starts_again().await;
    let session = way.create("codex").await;
    let thread = String::from(session.session_id.clone());
    let mut watcher = NativeProtocolConnection::connect(&way.codex.socket)
        .await
        .expect("a connection that is not attached to the thread");
    let list = || json!({"script": LIST_CODEX_TOOLS});
    let workspaces = || {
        let input = json!({
            "callerSessionId": session.session_id, "includeArchived": false,
            "cursor": {"order": "oldestFirst", "position": null}, "limit": 20,
        });
        call("codex", "router-workspace", "workspace_list", input)
    };

    for prompt in 1..=3 {
        // The history holds the calls of the earlier prompts, so the plan repeats them.
        let mut calls = Vec::new();
        for _ in 1..prompt {
            calls.extend([workspaces(), list()]);
        }
        calls.push(workspaces());
        let turn = way.turn("codex", &session, calls).await;

        let called = turn.results.last().expect("the newest call");
        assert!(called.contains(SESSION_WORKSPACE), "{prompt}: {called}");
        let listed = match turn.results.iter().rev().nth(1) {
            Some(listing) => servers_in(listing),
            // `turn` keeps the very first listing to itself.
            None => turn.servers,
        };
        assert_eq!(
            listed,
            ["router-coordination", "router-session", "router-workspace"],
            "{prompt}"
        );
        timeout(way.clock.as_ref(), STEP, unloaded(&mut watcher, &thread))
            .await
            .expect("Codex unloads the thread");
    }
    way.stop().await;
}

/// A program that Codex starts in place of the bridge: `script`, then the bridge itself.
fn bridge_after(folder: &Path, script: &str) -> PathBuf {
    let bridge = declared("CODEX_ROUTER_BINARY");
    let file = folder.join("bridge.sh");
    std::fs::write(
        &file,
        format!("#!/bin/sh\n{script}\nexec '{}' \"$@\"\n", bridge.display()),
    )
    .expect("the script");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).expect("a program");
    file
}

fn endpoints() -> Value {
    call("codex", "router-session", "endpoints_list", json!({}))
}

/// Codex gives a new thread's first turn one second for servers that are not ready, unless they
/// are required. The bridge of a busy Mac, or of a Router just installed, can need longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn the_first_prompt_of_a_codex_session_has_the_tools_of_a_slow_bridge() {
    let folder = tempfile::tempdir().expect("folder");
    let bridge = bridge_after(folder.path(), "sleep 5");
    let way = WholeWay::start_with(PlainSet::LeftOut, bridge, Started::Claude).await;

    let session = way.create("codex").await;
    let turn = way.turn("codex", &session, vec![endpoints()]).await;

    assert_eq!(
        turn.servers,
        ["router-coordination", "router-session", "router-workspace"]
    );
    assert!(
        turn.results[0].contains("claude-local"),
        "{:?}",
        turn.results
    );
    way.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires installed Claude and Codex, signed CODEX_ROUTER_BINARY and WHOLE_WAY_OUTPUT"]
async fn a_codex_session_whose_bridge_ends_at_once_is_refused_and_the_next_one_works() {
    let folder = tempfile::tempdir().expect("folder");
    let works = folder.path().join("works");
    let script = format!(
        "[ -e '{}' ] || {{ echo broken >&2; exit 7; }}",
        works.display()
    );
    let bridge = bridge_after(folder.path(), &script);
    let way = WholeWay::start_with(PlainSet::LeftOut, bridge, Started::Claude).await;

    let refused = way
        .try_create("codex")
        .await
        .expect_err("no tools, no session");
    std::fs::write(&works, b"").expect("the bridge works now");
    let session = way.create("codex").await;
    let turn = way.turn("codex", &session, vec![endpoints()]).await;

    let refused = format!("{refused:?}");
    assert!(
        refused.contains("the Router cannot give it its tools: required MCP servers failed to initialize: router-"),
        "{refused}"
    );
    assert!(
        turn.results[0].contains("claude-local"),
        "{:?}",
        turn.results
    );
    way.stop().await;
}
