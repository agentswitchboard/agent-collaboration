//! The real Unix listener, with a private home and a scripted Responses provider.
#![cfg(unix)]
use super::fixture::{id, prompt, provider};
use codex_app_server_harness::UnixConnector;
use router_clock::{RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};
use tokio_util::task::TaskTracker;

async fn model(listener: TcpListener) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.unwrap();
        let responds = line.starts_with("POST /v1/responses ");
        let mut length = 0;
        loop {
            line.clear();
            assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
            if line.trim().is_empty() {
                break;
            }
            if let Some(bytes) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = bytes.trim().parse::<usize>().unwrap()
            }
        }
        assert!(length <= 16 * 1024 * 1024);
        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();
        if !responds {
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            continue;
        }
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert!(body["input"].to_string().contains("M5C-contract"));
        let item = json!({"id":id(12),"type":"message","status":"completed","role":"assistant","content":[{"type":"output_text","text":"M5C-reply"}]});
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        for event in [
            json!({"type":"response.created","response":{"id":id(13),"status":"in_progress","output":[]}}),
            json!({"type":"response.output_item.done","output_index":0,"item":item}),
            json!({"type":"response.completed","response":{"id":id(13),"status":"completed","output":[item],"usage":{"input_tokens":1,"output_tokens":1,"total_tokens":2}}}),
        ] {
            let kind = event["type"].as_str().unwrap();
            socket
                .write_all(format!("event: {kind}\ndata: {event}\n\n").as_bytes())
                .await
                .unwrap();
        }
        socket.shutdown().await.unwrap();
        return;
    }
}

#[tokio::test]
#[ignore = "requires codex-cli 0.179.0 and a permitted private Unix socket"]
async fn installed_program_uses_the_scripted_provider() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("codex");
    let cwd = root.path().join("work");
    let endpoint = root.path().join("s");
    for dir in [&home, &cwd, &endpoint] {
        std::fs::create_dir(dir).unwrap()
    }
    let path = endpoint.join("rpc");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let config = format!(
        r#"model = "gpt-5.4"
model_provider = "standin"
approval_policy = "on-request"
sandbox_mode = "workspace-write"
[model_providers.standin]
name = "Scripted"
base_url = "http://{addr}/v1"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = false
[projects.{cwd:?}]
trust_level = "trusted"
"#
    );
    std::fs::write(home.join("config.toml"), config).unwrap();
    let mut command = Command::new("codex");
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root.path())
        .env("CODEX_HOME", &home)
        .env("TMPDIR", root.path())
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let version = command.as_std().get_program().to_os_string();
    let output = Command::new(&version)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root.path())
        .env("CODEX_HOME", &home)
        .arg("--version")
        .output()
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "codex-cli 0.179.0"
    );
    let mut child = command
        .args([
            "app-server",
            "--listen",
            &format!("unix://{}", path.display()),
        ])
        .spawn()
        .unwrap();
    let clock: Arc<dyn RuntimeClock> = Arc::new(SystemRuntimeClock::new());
    let tasks = TaskTracker::new();
    let client = provider(
        Arc::new(UnixConnector),
        path.clone(),
        clock.clone(),
        tasks.clone(),
    );
    timeout(clock.as_ref(), Duration::from_secs(45), async {
        while !path.exists() {
            assert!(child.try_wait().unwrap().is_none());
            tokio::task::yield_now().await
        }
        tokio::join!(model(listener), prompt(&client, cwd));
        tasks.close();
        tasks.wait().await;
    })
    .await
    .unwrap();
    child.kill().await.unwrap();
}
