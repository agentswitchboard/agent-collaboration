use super::RexPaneOfChat;
use router_clock::{ManualClock, RuntimeClock};
use std::{ffi::OsString, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const BLOCK: &str = "block:019f0000-0000-7000-8000-000000000001";

fn read_from(set: &[(&str, &str)]) -> Option<RexPaneOfChat> {
    RexPaneOfChat::from_environment(|name| {
        set.iter()
            .find(|(known, _)| *known == name)
            .map(|(_, value)| OsString::from(value))
    })
}

#[test]
fn a_real_pane_names_no_server_so_rex_own_address_is_used() {
    let pane = [
        ("HOME", "/Users/a tester"),
        ("REX_BLOCK", BLOCK),
        ("CLAUDE_CODE_SESSION_ID", "chat-1"),
    ];
    let found = read_from(&pane).unwrap();
    assert_eq!(
        (found.session_id.as_str(), found.harness),
        ("chat-1", "claude")
    );
    assert_eq!(found.rex_block, BLOCK);
    assert_eq!(
        found.rex_server,
        "unix:///Users/a%20tester/Library/Application%20Support/rex/server.sock"
    );
    let named = [&pane[..], &[("REX_SERVER", "unix:///private/own.sock")]].concat();
    assert_eq!(
        read_from(&named).unwrap().rex_server,
        "unix:///private/own.sock"
    );
}

#[test]
fn outside_rex_or_with_an_uncertain_chat_nothing_is_said() {
    let home = ("HOME", "/Users/tester");
    let block = ("REX_BLOCK", BLOCK);
    let claude = ("CLAUDE_CODE_SESSION_ID", "chat-1");
    for set in [
        vec![home, claude],
        vec![home, block],
        vec![block, claude],
        vec![home, claude, ("REX_BLOCK", " ")],
        vec![home, block, ("CLAUDE_CODE_SESSION_ID", "")],
        vec![home, block, claude, ("CODEX_THREAD_ID", "chat-2")],
        vec![home, block, claude, ("SWITCHBOARD_SESSION_ID", "chat-3")],
    ] {
        assert_eq!(read_from(&set), None, "{set:?}");
    }
}

fn pane() -> RexPaneOfChat {
    RexPaneOfChat {
        session_id: "chat-1".into(),
        harness: "claude",
        rex_server: "unix:///private/own.sock".into(),
        rex_block: BLOCK.into(),
    }
}

#[tokio::test]
async fn the_router_gets_one_line_and_a_command_waits_no_longer_than_its_limit() {
    let root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let pane = pane();
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    // No Router at all.
    pane.announce(root.path(), clock.as_ref()).await;
    let router = tokio::net::UnixListener::bind(root.path().join("host.sock")).unwrap();
    let answer = async {
        let (mut stream, _) = router.accept().await.unwrap();
        let mut heard = String::new();
        stream.read_to_string(&mut heard).await.unwrap();
        stream.write_all(b"any answer").await.unwrap();
        heard
    };
    let root = root.path();
    let (heard, ()) = tokio::join!(answer, pane.announce(root, clock.as_ref()));
    assert!(heard.ends_with("}\n") && heard.lines().count() == 1);
    assert!(heard.contains("bind_rex_surface"));
    assert_eq!(clock.monotonic_now(), router_clock::ClockInstant::ZERO);
    // A Router that hears and says nothing.
    let silent = async {
        let (stream, _) = router.accept().await.unwrap();
        while !clock
            .has_not_due_check_now(router_clock::ClockInstant::ZERO + Duration::from_millis(150))
        {
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_millis(150)).unwrap();
        stream
    };
    let (_stream, ()) = tokio::join!(silent, pane.announce(root, clock.as_ref()));
    assert_eq!(
        clock.monotonic_now(),
        router_clock::ClockInstant::ZERO + Duration::from_millis(150)
    );
}
