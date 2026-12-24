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
            gate.accept().await.expect("device accepted");
            peer.send(Message::text(json!({"method":"account/login/completed","params":{"loginId":"fixture","success":true}}).to_string())).await.expect("completed");
        }
    }
    std::future::pending::<()>().await;
}
