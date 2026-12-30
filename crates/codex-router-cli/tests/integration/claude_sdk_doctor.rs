//! Doctor checks the same SDK exports as the Host without starting a Claude turn.
use codex_router_cli::{CliContext, run_with_io_async};
use serde_json::{Value, json};
use std::{ffi::OsString, fs, os::unix::fs::symlink};

#[tokio::test]
async fn doctor_checks_node_global_claude_and_configured_sdk_without_acp() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let sdk = root.path().join("sdk");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&sdk).unwrap();
    let node = node_test_fixture::node_executable().unwrap();
    symlink(&node, bin.join("node")).unwrap();
    symlink(&node, bin.join("claude")).unwrap();
    let path = bin.to_str().unwrap();
    let context = CliContext::new(vec![("PATH".to_owned(), path.to_owned())]);
    fs::write(
        sdk.join("package.json"),
        json!({"name":"@anthropic-ai/claude-agent-sdk","version":"0.3.341"}).to_string(),
    )
    .unwrap();
    fs::write(
        sdk.join("sdk.mjs"),
        r#"
        export function query(){throw Error("doctor must never start a session")}
        export {query as resolveSettings,query as filterEscalatingDefaultMode,
            query as forkSession,query as renameSession,query as deleteSession,
            query as getSessionMessages};
    "#,
    )
    .unwrap();
    fs::write(
        root.path().join("settings.jsonc"),
        json!({
            "providers":{"version":1,"providers":{
                "claude":{"enabled":true,"sdkPath":sdk,"arguments":[]},
                "cursor":{"enabled":false,"arguments":["acp"]}
            }}
        })
        .to_string(),
    )
    .unwrap();

    let mut output = Vec::new();
    let mut errors = Vec::new();
    let mut args = ["codex-router", "doctor", "--json", "--router-root"]
        .map(OsString::from)
        .to_vec();
    args.push(root.path().as_os_str().to_owned());
    run_with_io_async(args, &context, &mut output, &mut errors)
        .await
        .unwrap();

    assert!(errors.is_empty());
    let report: Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(report["providers"][0]["executable"], "node");
    let diagnostics = &report["claude_sdk"];
    assert_eq!(diagnostics["global_claude"], json!(node));
    assert_eq!(diagnostics["installed_version"], "0.3.341", "{diagnostics}");
    assert_eq!(
        diagnostics["sdk_path"],
        json!(sdk.join("sdk.mjs").canonicalize().unwrap())
    );
    assert!(
        diagnostics["node_version"]
            .as_str()
            .unwrap()
            .split('.')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap()
            >= 22
    );
    assert!(diagnostics["warning"].is_null());
}
