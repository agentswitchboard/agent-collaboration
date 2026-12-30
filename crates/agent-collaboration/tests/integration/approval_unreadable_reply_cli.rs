//! `approvals/DEL-15` R48 through the compiled CLI: `approval decide` and `approval pass-on`
//! without `--operation-id` send a UUIDv7 minted before the request leaves. When the Router
//! answers something the CLI cannot read (a malformed `200 application/json`, a `500`), the
//! write may have taken effect, so the CLI prints that exact id as a lost write (exit 3). So
//! does an MCP tool error that does not declare no effect: undecodable structured content, or
//! `effect: "unknown"`. A pre-tool `400`, or a tool error declaring `effect: "none"`, proves
//! nothing ran and stays a definite refusal with no id.
//!
//! The Router here is a raw HTTP responder on the service socket, answering exactly the bytes
//! each case needs.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "The responder and CLI helpers fail the case at the unexpected boundary."
)]

use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::net::{UnixListener, UnixStream},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use serde_json::{Value, json};

const REQUEST: &str = "019a0000-0000-7000-8000-0000000d1b01";
const BEARER: &str = "sb_mcp_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// A one-call Router on `directory`'s socket: it skips the client's reachability probe,
/// answers the first tool call with `status`/`content_type`/`body`, and returns that call's
/// JSON-RPC request. Once `cli_done` is set, an empty connection ends it with `None`.
fn serve_one_call(
    directory: &Path,
    status: &'static str,
    content_type: &'static str,
    body: &'static str,
    cli_done: Arc<AtomicBool>,
) -> thread::JoinHandle<Option<Value>> {
    let listener = UnixListener::bind(directory.join("control.sock")).expect("bind the API socket");
    std::fs::write(
        directory.join("service.json"),
        json!({
            "version": 4,
            "serviceId": "00000000-0000-4000-8000-000000000001",
            "serviceEpoch": "00000000-0000-4000-8000-000000000002",
            "machineLabel": "raw-reply-host",
            "serviceVersion": env!("CARGO_PKG_VERSION"),
            "api": {"transport": "streamableHttpUnix", "path": "control.sock"},
            "mcp": {
                "session": {"transport":"streamableHttp","url":"http://127.0.0.1:0/mcp/session"},
                "coordination": {"transport":"streamableHttp","url":"http://127.0.0.1:0/mcp/coordination"},
                "workspace": {"transport":"streamableHttp","url":"http://127.0.0.1:0/mcp/workspace"}
            }
        })
        .to_string(),
    )
    .expect("write the manifest");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut length = None;
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).expect("read a header") == 0 {
                    break;
                }
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.trim().eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse::<usize>().ok();
                }
            }
            // The reachability probe connects and sends nothing; so does the case's own
            // wake-up once the CLI has exited.
            let Some(length) = length else {
                if cli_done.load(Ordering::SeqCst) {
                    return None;
                }
                continue;
            };
            let mut request = vec![0_u8; length];
            reader.read_exact(&mut request).expect("read the body");
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).expect("answer");
            return Some(serde_json::from_slice(&request).expect("a JSON-RPC request"));
        }
        None
    })
}

fn approval(directory: &Path, words: &[&str]) -> (Option<i32>, Value, String) {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .arg("approval")
        .args(words)
        .arg("--json")
        .arg("--service-directory")
        .arg(directory)
        .env("SWITCHBOARD_MCP_BEARER_TOKEN", BEARER)
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .output()
        .expect("CLI executes");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let printed = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|error| panic!("{error}: {stdout} / {stderr}"));
    (output.status.code(), printed, format!("{stdout}{stderr}"))
}

#[test]
fn an_unreadable_reply_prints_the_sent_id_and_a_no_effect_refusal_prints_none() {
    let cases = [
        (
            "200 OK",
            "application/json",
            "{\"jsonrpc\":\"2.0\",\"id\":1,",
            true,
        ),
        ("500 Internal Server Error", "text/plain", "failed", true),
        ("400 Bad Request", "text/plain", "bad request", false),
        // An MCP tool error whose structured content is no approval refusal.
        (
            "200 OK",
            "application/json",
            r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"?"}],"structuredContent":{"unexpected":true},"isError":true}}"#,
            true,
        ),
        // The listener's tool error for a call abandoned at shutdown: effect unknown.
        (
            "200 OK",
            "application/json",
            r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"stopped"}],"structuredContent":{"mcpResult":"error","kind":"unavailable","stage":"shutdown","effect":"unknown","message":"stopped"},"isError":true}}"#,
            true,
        ),
        // A tool error that declares nothing took effect.
        (
            "200 OK",
            "application/json",
            r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"invalid"}],"structuredContent":{"mcpResult":"error","kind":"protocolViolation","stage":"validation","effect":"none","message":"invalid"},"isError":true}}"#,
            false,
        ),
    ];
    for (status, content_type, body, uncertain) in cases {
        for words in [
            ["decide", REQUEST, "--option", "1"].as_slice(),
            ["pass-on", REQUEST].as_slice(),
        ] {
            // Arrange: an owner-only service directory with a short socket path.
            let directory = tempfile::Builder::new()
                .prefix("sock-")
                .tempdir_in("/tmp")
                .unwrap();
            let cli_done = Arc::new(AtomicBool::new(false));
            let router = serve_one_call(
                directory.path(),
                status,
                content_type,
                body,
                Arc::clone(&cli_done),
            );

            // Act
            let (code, printed, streams) = approval(directory.path(), words);
            cli_done.store(true, Ordering::SeqCst);
            drop(UnixStream::connect(directory.path().join("control.sock")));
            let call = router
                .join()
                .unwrap()
                .unwrap_or_else(|| panic!("the CLI never called a tool: {streams}"));

            // Assert: the request carried a UUIDv7 the CLI minted.
            let sent = call["params"]["arguments"]["operationId"]
                .as_str()
                .unwrap_or_else(|| panic!("{call}"))
                .to_owned();
            assert_eq!(uuid::Uuid::parse_str(&sent).unwrap().get_version_num(), 7);
            assert_eq!(code, Some(3), "{status} {words:?}: {printed}");
            assert_eq!(printed["kind"], "refused", "{printed}");
            if uncertain {
                assert_eq!(
                    printed["value"],
                    json!({"kind": "answerLost", "reason": {"kind": "write", "operationId": sent}}),
                    "{status} {words:?}"
                );
            } else {
                assert_eq!(
                    printed["value"]["kind"], "transportUnavailable",
                    "{printed}"
                );
                assert!(
                    !streams.contains(&sent),
                    "{status} printed the id: {streams}"
                );
            }
            assert!(!streams.contains(BEARER), "the bearer was printed");
        }
    }
}
