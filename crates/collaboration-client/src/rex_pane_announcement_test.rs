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
fn only_matching_session_overrides_preserve_the_harness_identity() {
    let mut vars = vec![
        ("HOME", "/home/test"),
        ("REX_BLOCK", BLOCK),
        ("ANTIGRAVITY_CONVERSATION_ID", "chat-1"),
        ("SWITCHBOARD_SESSION_ID", "chat-1"),
    ];
    let bound = read_from(&vars).expect("matching session");
    assert_eq!(bound.session_id, "chat-1");
    assert_eq!(bound.harness, "antigravity");
    vars.push(("CODEX_THREAD_ID", "chat-1"));
    assert_eq!(read_from(&vars), None);
    vars.pop();
    vars.pop();
    vars.push(("SWITCHBOARD_SESSION_ID", "other"));
    assert_eq!(read_from(&vars), None);
}

#[test]
fn blank_session_overrides_leave_the_sole_harness_in_control() {
    for blank in ["", "   ", "\t\n"] {
        let chat = read_from(&[
            ("HOME", "/home/test"),
            ("REX_BLOCK", BLOCK),
            ("ANTIGRAVITY_CONVERSATION_ID", "chat-1"),
            ("SWITCHBOARD_SESSION_ID", blank),
        ])
        .expect("blank override uses the harness");
        assert_eq!(chat.session_id, "chat-1");
        assert_eq!(chat.harness, "antigravity");
        assert_eq!(chat.rex_block, BLOCK);
    }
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

fn operator_socket_root() -> tempfile::TempDir {
    // Leave room for host.sock under the same deep temp roots as the CLI tests.
    tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .tempdir()
        .unwrap()
}

#[tokio::test]
async fn the_router_gets_one_line_and_a_command_waits_no_longer_than_its_limit() {
    let root = operator_socket_root();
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
            .has_not_due_check_now(router_clock::ClockInstant::ZERO + Duration::from_millis(1500))
        {
            tokio::task::yield_now().await;
        }
        clock.advance(Duration::from_millis(1500)).unwrap();
        stream
    };
    let (_stream, ()) = tokio::join!(silent, pane.announce(root, clock.as_ref()));
    assert_eq!(
        clock.monotonic_now(),
        router_clock::ClockInstant::ZERO + Duration::from_millis(1500)
    );
}

async fn bind_reply(stream: &mut tokio::net::UnixStream, classification: &str) {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    let request: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        request["request"]["bind_rex_surface"]["session_id"],
        "chat-1"
    );
    let reply = serde_json::json!({
        "protocol_version": 1,
        "frame": {"frame":"terminal","payload":{
            "request": request["request"], "classification":classification
        }}
    });
    stream
        .write_all(format!("{reply}\n").as_bytes())
        .await
        .unwrap();
    stream.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_slow_host_still_confirms_the_same_pane() {
    let root = operator_socket_root();
    let router = tokio::net::UnixListener::bind(root.path().join("host.sock")).unwrap();
    let clock = ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap());
    let chat = pane();
    let bind = chat.try_bind(root.path(), &clock);
    tokio::pin!(bind);
    let (mut stream, _) = tokio::select! {
        peer = router.accept() => peer.unwrap(),
        bound = &mut bind => panic!("early answer: {bound}"),
    };
    clock.advance(Duration::from_millis(750)).unwrap();
    tokio::select! {
        biased;
        bound = &mut bind => panic!("timed out early: {bound}"),
        () = bind_reply(&mut stream, "succeeded") => {}
    }
    assert!(bind.await);
}

/// Keep the first bind open until an admitted call returns in one history,
/// and complete it before the first call in the other two.
#[tokio::test]
async fn the_bridge_retries_only_a_failed_binding_and_only_after_an_admitted_call() {
    use crate::mcp_stdio_bridge::{
        RouterMcpEndpointUrl, ToolSchemaPatterns, run_mcp_stdio_bridge_with_rex,
    };
    use axum::{Json, Router, http::StatusCode, routing::post};
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, BufReader, duplex};

    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let http = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = RouterMcpEndpointUrl::parse(&format!(
        "http://{}/mcp/coordination",
        http.local_addr().unwrap()
    ))
    .unwrap();
    let app = Router::new().route("/mcp/coordination", post(|Json(call): Json<Value>| async move {
        let id = call["id"].as_u64().unwrap();
        let status = if id == 2 { StatusCode::FORBIDDEN } else { StatusCode::OK };
        let result = match id {
            3 => json!({"isError":true}),
            4 => json!({"structuredContent":{"kind":"refused","value":{"reason":"sessionNotAdmitted"}}}),
            _ => json!({"structuredContent":{"kind":"returned","value":{}}}),
        };
        (status, Json(json!({"jsonrpc":"2.0","id":id,"result":result})))
    }));
    let server = tokio::spawn(async move { axum::serve(http, app).await });
    for (initial, delayed) in [
        ("succeeded", false),
        ("unavailable", false),
        ("unavailable", true),
    ] {
        let root = operator_socket_root();
        let router = tokio::net::UnixListener::bind(root.path().join("host.sock")).unwrap();
        let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
        let (mut client, input) = duplex(4096);
        let (output, reader) = duplex(4096);
        let mut replies = BufReader::new(reader).lines();
        let bridge = run_mcp_stdio_bridge_with_rex(
            endpoint.clone(),
            ToolSchemaPatterns::AsServed,
            None,
            clock,
            input,
            output,
            Some((pane(), root.path().to_owned())),
        );
        let exchanges = async {
            let (mut first, _) = router.accept().await.unwrap();
            if !delayed {
                bind_reply(&mut first, initial).await;
            }
            for id in 1..=10 {
                let method = if id == 1 { "tools/list" } else { "tools/call" };
                let name = match id {
                    5 => "message_inbox",
                    6 => "message_address",
                    _ => "wake_list",
                };
                let caller = if id == 7 { "other" } else { "chat-1" };
                let call = json!({"jsonrpc":"2.0","id":id,"method":method,
                    "params":{"name":name,"arguments":{"callerSessionId":caller}}});
                client
                    .write_all(format!("{call}\n").as_bytes())
                    .await
                    .unwrap();
                let retry = id == 8 && initial == "unavailable";
                let line = tokio::select! {
                    biased;
                    _ = router.accept(), if !retry => panic!("unexpected bind during call {id}"),
                    line = replies.next_line() => line.unwrap().unwrap(),
                };
                let reply: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(reply["id"], id);
                if retry {
                    if delayed {
                        bind_reply(&mut first, initial).await;
                    }
                    let (mut second, _) = router.accept().await.unwrap();
                    bind_reply(&mut second, "unavailable").await;
                }
            }
            drop(client);
            assert!(replies.next_line().await.unwrap().is_none());
        };
        let (run, ()) = tokio::join!(bridge, exchanges);
        run.unwrap();
    }
    server.abort();
    let _stopped = server.await;
}
