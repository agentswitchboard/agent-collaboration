use super::*;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::{accept_async, tungstenite::Message};

pub(super) fn install(root: &Path) {
    let exe = root.join("codex/packages/standalone/current/codex");
    let selector = format!(
        "{}::device_server",
        module_path!().split_once("::").expect("module").1
    );
    let mut args = Vec::<String>::new();
    for item in codex_native_integration::router_permission_profile_overrides() {
        args.extend(["-c".into(), item]);
    }
    args.extend([
        "-c".into(),
        r#"cli_auth_credentials_store="file""#.into(),
        "app-server".into(),
        "--listen".into(),
    ]);
    let source=r#"
import fs from "node:fs";
import path from "node:path";
const root=ROOT_PATH;
const home=process.env.CODEX_HOME;
if (!home || path.dirname(home)!==path.join(root,"harness-profiles"))process.exit(2);
const args=process.argv.slice(2);
if (JSON.stringify(args)==='["login","--with-api-key"]'){
    if (fs.readFileSync(0,"utf8")!=="fixture-handoff-canary")process.exit(2);
    fs.writeFileSync(path.join(home,"auth.json"),JSON.stringify({OPENAI_API_KEY:"fixture-handoff-canary"}),{mode:0o600});
    process.exit(0);
}
const socket=args.pop();
if(JSON.stringify(args)!==JSON.stringify(EXPECTED_ARGS)||!socket?.startsWith("unix://"+path.join(root,"s")+"/"))process.exit(2);
const binary=TEST_BINARY;
process.execve(binary,[binary,"--exact",SELECTOR],{...process.env,ACCOUNT_TEST_DEVICE_SOCKET:socket.slice(7),ACCOUNT_TEST_ROOT:root});
"#.replace("ROOT_PATH",&json!(root).to_string()).replace("EXPECTED_ARGS",&json!(args).to_string())
.replace("TEST_BINARY",&json!(std::env::current_exe().expect("test executable")).to_string()).replace("SELECTOR",&json!(selector).to_string());
    executable(
        &exe,
        format!(
            "#!{}{}",
            node_test_fixture::node_executable()
                .expect("fixture Node")
                .display(),
            source
        ),
    );
}

#[tokio::test]
async fn device_server() {
    let Some(socket) = std::env::var_os("ACCOUNT_TEST_DEVICE_SOCKET") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("ACCOUNT_TEST_ROOT").expect("fixture root"));
    let gate = tokio::net::UnixListener::bind(root.join("device-release")).expect("device gate");
    let listener = tokio::net::UnixListener::bind(socket).expect("device socket");
    let mut peer = accept_async(listener.accept().await.expect("connection").0)
        .await
        .expect("handshake");
    for method in [
        "initialize",
        "initialized",
        "account/login/start",
        "account/read",
    ] {
        let frame = peer.next().await.expect("request").expect("frame");
        let input: serde_json::Value =
            serde_json::from_slice(&frame.into_data()).expect("request JSON");
        assert_eq!(
            input.get("method").and_then(serde_json::Value::as_str),
            Some(method)
        );
        if method == "initialized" {
            continue;
        }
        let result = match method {
            "initialize" => json!({}),
            "account/login/start" => {
                assert_eq!(
                    input.get("params"),
                    Some(&json!({"type":"chatgptDeviceCode"}))
                );
                json!({"type":"chatgptDeviceCode","loginId":"fixture","verificationUrl":"https://example.invalid/device","userCode":"DEVICE-FIXTURE"})
            }
            "account/read" => {
                json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":null,"planType":"plus"},
                "workspaceRouting":{"chatgptAccountId":"fixture","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}})
            }
            _ => panic!("unexpected device method"),
        };
        peer.send(Message::text(
            json!({"id":input.get("id").expect("id"),"result":result}).to_string(),
        ))
        .await
        .expect("answer");
        if method == "account/login/start" {
            if root.join("expect-turn").exists() {
                // Keep the device request unanswered until the other session sends its turn.
                let mut session =
                    accept_async(listener.accept().await.expect("session connection").0)
                        .await
                        .expect("session handshake");
                for method in ["initialize", "initialized", "turn/start"] {
                    let frame = session
                        .next()
                        .await
                        .expect("session request")
                        .expect("session frame");
                    let request: serde_json::Value =
                        serde_json::from_slice(&frame.into_data()).expect("session JSON");
                    assert_eq!(request.get("method"), Some(&json!(method)));
                    if method == "initialized" {
                        continue;
                    }
                    let answer = if method == "turn/start" {
                        assert_eq!(
                            request.pointer("/params/threadId"),
                            Some(&json!("existing"))
                        );
                        assert_eq!(
                            request.pointer("/params/input/0/text"),
                            Some(&json!("still here"))
                        );
                        json!({"turn":{"id":"accepted"}})
                    } else {
                        json!({})
                    };
                    session
                        .send(Message::text(
                            json!({"id":request.get("id").expect("id"),"result":answer})
                                .to_string(),
                        ))
                        .await
                        .expect("session response");
                }
            }
            gate.accept().await.expect("device accepted");
            peer.send(Message::text(json!({"method":"account/login/completed","params":{"loginId":"fixture","success":true}}).to_string())).await.expect("completed");
        }
    }
    std::future::pending::<()>().await;
}

#[tokio::test]
async fn device_login_waiting_for_the_person_allows_a_turn_on_the_same_profile() {
    use codex_account_adapter::{
        CodexAccountAdapter, CodexDeviceLogin, CodexHomeManager, CodexRpcTransport,
        CodexTransportConnector, UnixSocketCodexConnector,
    };
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfile, AccountProfileId, AuthProbeResult, CeremonyId,
        CreditUsagePolicy, DoorEpoch, HarnessAccountAdapter, HarnessAuthMethod, LaunchMode,
        PrincipalSlotId, ProfileAdminStatus,
    };
    let dir = tempfile::tempdir_in("/tmp").expect("short root");
    let root = dir.path().canonicalize().expect("fixture root");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private root");
    install(&root);
    fs::write(root.join("expect-turn"), "").expect("turn gate");
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("clock")));
    let homes = CodexHomeManager::for_router_root(&root, root.join("codex")).expect("manager");
    let profile = AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [7; 10]),
        harness: AccountHarnessKind::Codex,
        label: "device".to_owned().try_into().expect("label"),
        owner_person_id: OWNER.parse().expect("owner"),
        auth_method: HarnessAuthMethod::OAuth,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        local_principal_digest: None,
        principal_slot_id: Some(PrincipalSlotId::new_v7(1, [8; 10])),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let executable = root.join("codex/packages/standalone/current/codex");
    let lifetime = Duration::from_secs(900);
    let mut start = std::pin::pin!(CodexDeviceLogin::start(
        homes.clone(),
        profile.clone(),
        executable.clone(),
        clock.clone(),
        CeremonyId::new_v7(1, [9; 10]),
        lifetime,
        std::future::pending(),
    ));
    let (login, _) = loop {
        tokio::select! {
            result = &mut start => break result.expect("device challenge"),
            () = tokio::task::yield_now() => {
                if !clock.active_waits().is_empty() { clock.advance(Duration::from_millis(50)).expect("connector"); }
            }
        }
    };
    let mut finish = std::pin::pin!(login.finish());
    tokio::select! { biased; _ = &mut finish => panic!("device flow settled before approval"), () = std::future::ready(()) => {} }
    clock.advance(Duration::from_secs(3600)).expect("one hour");
    let connector = || UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(5));
    let adapter = CodexAccountAdapter::new(
        homes.clone(),
        connector(),
        clock.clone(),
        executable,
        false,
        lifetime,
    );
    let session = workspace_ids::SessionRef {
        machine_id: String::from(profile.profile_id).parse().expect("machine"),
        session_id: "existing".parse().expect("session"),
    };
    let turn = async {
        let spec = adapter
            .launch_spec(
                &profile,
                &profile.owner_person_id,
                DoorEpoch::initial().next().expect("epoch"),
                LaunchMode::RestorePinned { session },
            )
            .await
            .expect("restore");
        let home = adapter
            .prepare(&profile)
            .await
            .expect("prepare same account");
        assert_eq!(spec.socket_path, home.socket_path);
        let mut peer = connector()
            .connect(&home)
            .await
            .expect("same account socket");
        let answer = peer
            .request(
                "turn/start",
                json!({"threadId":"existing","input":[{"type":"text","text":"still here"}]}),
            )
            .await
            .expect("turn reply");
        assert_eq!(answer.pointer("/turn/id"), Some(&json!("accepted")));
    };
    tokio::select! {
        _ = &mut finish => panic!("login ended while the person was still deciding"),
        () = turn => {}
    }
    use switchboard_account_contracts::AccountDirectoryLockPort;
    let held = homes
        .lock_directory(&profile)
        .await
        .expect("hold result save");
    tokio::net::UnixStream::connect(root.join("device-release"))
        .await
        .expect("person approves");
    let retry = clock.monotonic_now() + Duration::from_millis(100);
    tokio::select! {
        _ = &mut finish => panic!("save skipped lock"),
        () = clock.not_due_check_now(retry) => {}
    }
    clock
        .advance(Duration::from_secs(3600))
        .expect("hour after approval");
    let retry = clock.monotonic_now() + Duration::from_millis(200);
    tokio::select! {
        _ = &mut finish => panic!("completed login was lost"),
        () = clock.not_due_check_now(retry) => {}
    }
    drop(held);
    clock.advance(Duration::from_millis(200)).expect("save now");
    assert!(matches!(
        finish.await.expect("finish"),
        AuthProbeResult::Authenticated { .. }
    ));
}
