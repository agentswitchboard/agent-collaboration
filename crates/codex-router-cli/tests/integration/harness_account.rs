#![deny(clippy::wildcard_enum_match_arm)]
mod credential_commands;

use serde_json::Value;
use std::{os::unix::fs::PermissionsExt, process::Command};
use switchboard_account_contracts::{AccountProfileId, AccountProfileStorePort};

#[tokio::test]
async fn compiled_harness_account_floor_persists_and_refuses_out_of_range_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_codex-router"))
            .arg("harness-account")
            .args(args)
            .arg("--router-root")
            .arg(root)
            .arg("--json")
            .env("HOME", dir.path())
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let owner = String::from(AccountProfileId::new_v7(1, [2; 10]));
    let row = ok(&[
        "codex",
        "add",
        "--label",
        "alpha",
        "--owner-person-id",
        &owner,
    ]);
    assert_eq!(row["owner_person_id"], owner);
    assert_eq!(row["auth_method"], "oauth");
    assert!(row.get("credential").is_none());
    let id = row["profile_id"].as_str().unwrap();
    let key = AccountProfileId::try_from(id.to_owned()).unwrap();
    let store =
        switchboard_account_store::AccountStore::open(&root.join("harness-accounts.sqlite"))
            .await
            .unwrap();
    assert_eq!(ok(&["codex", "list"])[0], row);
    let stored = store.load_profile(key).await.unwrap().unwrap();
    assert!(stored.principal_slot_id.is_some() && stored.local_principal_digest.is_none());
    let keyed = ok(&[
        "codex",
        "add",
        "--label",
        "beta",
        "--owner-person-id",
        &owner,
        "--auth-method",
        "api-key",
    ]);
    assert_eq!(keyed["auth_method"], "apiKey");
    let api_id = keyed["profile_id"].as_str().unwrap();
    let api_profile = store
        .load_profile(AccountProfileId::try_from(api_id.to_owned()).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(api_profile.principal_slot_id.is_some());
    assert_ne!(stored.principal_slot_id, api_profile.principal_slot_id);
    assert_eq!(ok(&["sync-profile", "--profile", api_id])["synced"], true);
    let refused = run(&[
        "codex",
        "login",
        "--profile",
        api_id,
        "--codex-executable",
        "/usr/bin/false",
    ]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("OAuth"));
    for (action, status) in [
        ("disable", "Disabled"),
        ("enable", "Enabled"),
        ("drain", "Draining"),
    ] {
        assert_eq!(
            ok(&["codex", action, "--profile", id])["admin_status"],
            status
        );
    }
    for value in [0, 10000, 1200] {
        assert_eq!(
            ok(&["floor", id, &value.to_string()])["weekly_quota_floor_bps"],
            value
        );
        assert_eq!(
            store
                .load_profile(key)
                .await
                .unwrap()
                .unwrap()
                .weekly_quota_floor_bps
                .unwrap()
                .as_bps(),
            value
        );
    }
    let bad = run(&["floor", id, "10001"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("0..=10000"));
    assert_eq!(
        ok(&["codex", "status", "--profile", id])["weekly_quota_floor_bps"],
        1200
    );
    assert!(ok(&["floor", id, "clear"])["weekly_quota_floor_bps"].is_null());
    assert_eq!(
        store
            .load_profile(key)
            .await
            .unwrap()
            .unwrap()
            .weekly_quota_floor_bps,
        None
    );
    assert_eq!(
        ok(&["codex", "retire", "--profile", id])["admin_status"],
        "Retired"
    );
}

#[tokio::test]
async fn device_login_waits_for_completion_and_reaps_the_owned_server() {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    use std::{
        fs,
        io::{BufRead, BufReader},
        os::unix::net::UnixStream,
        process::Stdio,
    };
    if let Some(socket) = std::env::var_os("MOCK_LOGIN_SOCKET") {
        serve_login(std::path::Path::new(&socket)).await.unwrap();
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_codex-router"));
        cmd.env("HOME", root)
            .args(["harness-account", "--router-root"])
            .arg(root)
            .args(["--json", "codex"]);
        cmd
    };
    let owner = String::from(AccountProfileId::new_v7(3, [1; 10]));
    let out = command()
        .args(["add", "--label", "test", "--owner-person-id", &owner])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let row: Value = serde_json::from_slice(&out.stdout).unwrap();
    let id = row["profile_id"].as_str().unwrap();
    let executable = root.join("mock-codex.ts");
    let module = module_path!().split_once("::").unwrap().1;
    let selector =
        format!("{module}::device_login_waits_for_completion_and_reaps_the_owned_server");
    // Exec preserves the PID, so the Rust WebSocket peer is the CLI's own child.
    fs::write(&executable,format!(r#"#!{}
const socket = process.argv[process.argv.indexOf("--listen") + 1];
if (!socket.startsWith("unix://") || !process.argv.includes("app-server")) process.exit(2);
const binary = {};
process.execve(binary, [binary, "--exact", "{}"], {{...process.env, MOCK_LOGIN_SOCKET:socket.slice(7)}});
"#,node_test_fixture::node_executable().unwrap().display(),serde_json::to_string(&std::env::current_exe().unwrap()).unwrap(),selector)).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    for result in ["success", "refusal", "error", "closed"] {
        let ready = root.join(result);
        let mut child = command()
            .args(["login", "--profile", id, "--codex-executable"])
            .arg(&executable)
            .env("MOCK_RESULT", result)
            .env("OPENAI_API_KEY", "fixture")
            .env("OPENAI_BASE_URL", "fixture")
            .env("CODEX_API_KEY", "fixture")
            .env("CODEX_ACCESS_TOKEN", "fixture")
            .env("CODEX_AUTHAPI_BASE_URL", "fixture")
            .env("CODEX_SQLITE_HOME", "fixture")
            .env("CODEX_ROUTER_TOKEN", "fixture")
            .env("SSH_AUTH_SOCK", "fixture-socket")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        if line.is_empty() {
            let output = child.wait_with_output().unwrap();
            panic!(
                "no challenge for {result}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let challenge: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            challenge["verification_uri"],
            "https://example.invalid/device"
        );
        assert_eq!(challenge["user_code"], "ABCD-EFGH");
        let pid = Pid::from_raw(
            fs::read_to_string(root.join("pid"))
                .unwrap()
                .parse()
                .unwrap(),
        );
        let profile_lock =
            fs::File::open(root.join("harness-profiles").join(id).join("profile.lock")).unwrap();
        profile_lock
            .try_lock()
            .expect("profile free during device login");
        profile_lock.unlock().unwrap();
        let _release = UnixStream::connect(ready).unwrap();
        let output = child.wait_with_output().unwrap();
        profile_lock.try_lock().unwrap();
        assert_eq!(
            output.status.success(),
            result == "success",
            "{result}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            kill(pid, None),
            Err(Errno::ESRCH),
            "login server not reaped"
        );
    }
}

async fn serve_login(socket: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio::net::UnixListener;
    use tokio_tungstenite::{accept_async, tungstenite::Message};
    let home = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("missing HOME")?);
    if !std::path::PathBuf::from(std::env::var_os("CODEX_HOME").ok_or("missing CODEX_HOME")?)
        .starts_with(home.join("harness-profiles"))
    {
        return Err("wrong child home".into());
    }
    if std::env::var("SSH_AUTH_SOCK")? != "fixture-socket" {
        return Err("user environment missing".into());
    }
    for var in [
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CODEX_AUTHAPI_BASE_URL",
        "CODEX_SQLITE_HOME",
        "CODEX_ROUTER_TOKEN",
    ] {
        if std::env::var_os(var).is_some() {
            return Err("unexpected credential environment".into());
        }
    }
    let result = std::env::var("MOCK_RESULT")?;
    let release = UnixListener::bind(home.join(&result))?;
    std::fs::write(home.join("pid"), std::process::id().to_string())?;
    if !socket.starts_with(home.join("s")) {
        return Err("not an isolated socket".into());
    }
    if socket.exists() {
        std::fs::remove_file(socket)?;
    }
    let listener = UnixListener::bind(socket)?;
    let mut peer = accept_async(listener.accept().await?.0).await?;
    for method in ["initialize", "initialized", "account/login/start"] {
        let frame = peer.next().await.ok_or("missing request")??;
        let input: Value = serde_json::from_slice(&frame.into_data())?;
        if input.get("method").and_then(Value::as_str) != Some(method) {
            return Err("wrong method".into());
        }
        if method == "initialized" {
            continue;
        }
        let response = if method == "initialize" {
            json!({})
        } else {
            if input.get("params") != Some(&json!({"type":"chatgptDeviceCode"})) {
                return Err("wrong login method".into());
            }
            json!({"type":"chatgptDeviceCode","loginId":"login","verificationUrl":"https://example.invalid/device","userCode":"ABCD-EFGH"})
        };
        peer.send(Message::text(
            json!({"id":input.get("id").ok_or("missing request ID")?,"result":response})
                .to_string(),
        ))
        .await?;
    }
    release.accept().await?;
    if result == "closed" {
        peer.close(None).await?;
    } else {
        let mut params = json!({"loginId":"login","success":result!="refusal"});
        if result == "error" {
            params
                .as_object_mut()
                .ok_or("params")?
                .insert("error".into(), json!("failed"));
        }
        peer.send(Message::text(
            json!({"method":"account/login/completed","params":params}).to_string(),
        ))
        .await?;
    }
    if result == "success" {
        let frame = peer.next().await.ok_or("missing confirmation")??;
        let request: Value = serde_json::from_slice(&frame.into_data())?;
        if request.get("method") != Some(&json!("account/read")) {
            return Err("expected account read".into());
        }
        peer.send(Message::text(json!({"id":request.get("id").ok_or("missing request id")?,"result":{
            "requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":null,"planType":"plus"},
            "workspaceRouting":{"chatgptAccountId":"one","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}
        }}).to_string())).await?;
    }
    std::future::pending().await
}
