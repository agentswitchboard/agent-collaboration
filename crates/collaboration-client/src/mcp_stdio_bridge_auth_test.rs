use std::sync::{Arc, Mutex};

use axum::{Router, extract::State, http::HeaderMap, routing::post};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, duplex};

use super::{
    McpStdioBridgeError, RouterMcpEndpointUrl, ToolSchemaPatterns, load_bearer_token_file,
    run_mcp_stdio_bridge_with_bearer_token,
};

fn write_token_file(path: &std::path::Path, content: &str, mode: u32) {
    std::fs::write(path, content).expect("write token file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
            .expect("set token file mode");
    }
    #[cfg(not(unix))]
    let _ = mode;
}

#[test]
fn bearer_token_file_loader_validates_and_never_echoes_secret() {
    let dir = tempfile::tempdir().expect("tempdir");

    let missing = dir.path().join("missing.token");
    assert!(matches!(
        load_bearer_token_file(&missing),
        Err(McpStdioBridgeError::InvalidBearerTokenFile(_))
    ));

    let empty = dir.path().join("empty.token");
    write_token_file(&empty, "  \n\t ", 0o600);
    assert!(matches!(
        load_bearer_token_file(&empty),
        Err(McpStdioBridgeError::InvalidBearerTokenFile(_))
    ));

    let oversized = dir.path().join("oversized.token");
    let big_secret = "x".repeat(4097);
    write_token_file(&oversized, &big_secret, 0o600);
    let err = load_bearer_token_file(&oversized).expect_err("oversized must fail");
    assert!(!err.to_string().contains("xxxx"));

    let invalid = dir.path().join("invalid.token");
    write_token_file(&invalid, "sb_mcp_bad\x7fsecret", 0o600);
    let err = load_bearer_token_file(&invalid).expect_err("control char must fail");
    assert!(!err.to_string().contains("sb_mcp_bad"));

    let valid = dir.path().join("valid.token");
    write_token_file(&valid, "sb_mcp_0123456789abcdef\n", 0o600);
    let loaded = load_bearer_token_file(&valid).expect("valid 0600 token loads");
    assert_eq!(loaded.as_str(), "sb_mcp_0123456789abcdef");

    #[cfg(unix)]
    {
        // Insecure group/world-readable file (0644) MUST fail closed.
        let world_readable = dir.path().join("insecure.token");
        write_token_file(&world_readable, "sb_mcp_0123456789abcdef\n", 0o644);
        let err =
            load_bearer_token_file(&world_readable).expect_err("0644 token file must be rejected");
        assert!(
            err.to_string().contains("permissions"),
            "expected permissions error, got: {err}"
        );
        assert!(!err.to_string().contains("sb_mcp_0123456789abcdef"));

        // Symlink pointing to a 0600 token file MUST fail closed.
        let symlink_path = dir.path().join("symlink.token");
        std::os::unix::fs::symlink(&valid, &symlink_path).expect("create symlink");
        let err = load_bearer_token_file(&symlink_path).expect_err("symlink must be rejected");
        assert!(
            err.to_string().contains("regular file"),
            "expected regular file error, got: {err}"
        );
        assert!(!err.to_string().contains("sb_mcp_0123456789abcdef"));
    }
}

#[tokio::test]
async fn stdio_bridge_attaches_bearer_token_header_on_every_post() {
    // The bridge's HTTP client needs the process TLS provider its entry installs.
    switchboard_outbound_tls::install_post_quantum_tls_provider().expect("TLS provider");
    let dir = tempfile::tempdir().expect("tempdir");
    let token_path = dir.path().join("session.token");
    write_token_file(&token_path, "sb_mcp_bridge_secret_token", 0o600);
    let token = load_bearer_token_file(&token_path).expect("load token");

    let seen_headers: Arc<Mutex<Vec<Option<String>>>> = Arc::default();
    let captured = Arc::clone(&seen_headers);
    let app = Router::new()
        .route(
            "/mcp/session",
            post(
                |State(seen): State<Arc<Mutex<Vec<Option<String>>>>>,
                 headers: HeaderMap,
                 body: String| async move {
                    let auth = headers
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|value| value.to_str().ok())
                        .map(str::to_owned);
                    seen.lock().expect("lock").push(auth);
                    let parsed: Value = serde_json::from_str(&body).expect("json");
                    let id = parsed.get("id").cloned().unwrap_or(json!(1));
                    axum::Json(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "ok": true }
                    }))
                },
            ),
        )
        .with_state(captured);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let endpoint = RouterMcpEndpointUrl::parse(&format!("http://{addr}/mcp/session")).expect("url");
    let (mut client_in, bridge_in) = duplex(4096);
    let (bridge_out, client_out) = duplex(4096);
    let clock: Arc<dyn router_clock::RuntimeClock> =
        Arc::new(router_clock::SystemRuntimeClock::new());
    let bridge = tokio::spawn(run_mcp_stdio_bridge_with_bearer_token(
        endpoint,
        ToolSchemaPatterns::AsServed,
        Some(token),
        clock,
        bridge_in,
        bridge_out,
    ));

    let mut reader = BufReader::new(client_out);
    for id in [1, 2] {
        let req = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list"});
        client_in
            .write_all(format!("{req}\n").as_bytes())
            .await
            .expect("write");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("read");
        let reply: Value = serde_json::from_str(&line).expect("reply json");
        assert_eq!(reply["id"], json!(id));
        assert_eq!(reply["result"]["ok"], json!(true));
    }
    drop(client_in);
    bridge.await.expect("join").expect("bridge ok");
    server.abort();

    let recorded = seen_headers.lock().expect("lock").clone();
    assert_eq!(
        recorded,
        vec![
            Some("Bearer sb_mcp_bridge_secret_token".to_owned()),
            Some("Bearer sb_mcp_bridge_secret_token".to_owned()),
        ]
    );
}
