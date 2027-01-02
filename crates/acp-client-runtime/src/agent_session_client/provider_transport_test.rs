use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tokio::io::AsyncReadExt as _;

const CHILD_ENV: &str = "ACP_REX_STRIP_PARENT_CHILD";
const SENTINEL: &str = "REX_STRIP_ACP_VERIFIED";

fn child_selector(test_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{relative}::{test_name}")
}

fn parse_env_output(raw: &[u8]) -> BTreeMap<String, String> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
        })
        .collect()
}

#[test]
fn spawn_strips_inherited_and_explicit_rex_vars_for_both_env_policies() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(child_selector("rex_strip_parent_child_entrypoint"))
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("REX_BLOCK", "block:019f0000-0000-7000-8000-000000000001")
        .env("REX_SERVER", "unix:///tmp/rex.sock")
        .env("REX_SESSION", "session:parent")
        .env("REX_APP", "rex")
        .env("REX_CUSTOM_LEAK", "custom")
        .env("KEEP_NON_REX_MARKER", "ok")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("test result: ok. 1 passed;"),
        "child selector must execute exactly one test:\n{stdout}"
    );
    assert!(
        stdout.contains(SENTINEL),
        "child entrypoint did not emit verification sentinel:\n{stdout}"
    );
}

#[tokio::test]
async fn rex_strip_parent_child_entrypoint() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    for key in [
        "REX_BLOCK",
        "REX_SERVER",
        "REX_SESSION",
        "REX_APP",
        "REX_CUSTOM_LEAK",
    ] {
        assert!(
            std::env::var_os(key).is_some(),
            "parent harness must inherit {key} for real stripping proof"
        );
    }
    assert_eq!(std::env::var("KEEP_NON_REX_MARKER").as_deref(), Ok("ok"));

    for policy in [
        crate::LaunchEnvPolicy::InheritWithOverrides,
        crate::LaunchEnvPolicy::ClearAndAllowlist,
    ] {
        let launch = ExternalProviderLaunch {
            env_policy: policy.clone(),
            executable: PathBuf::from("/usr/bin/env"),
            arguments: Vec::new(),
            environment: vec![
                ("REX_EXPLICIT".to_owned(), "leak".to_owned()),
                ("EXPLICIT_KEEP".to_owned(), "yes".to_owned()),
            ],
            persistence_target: crate::ProviderPersistenceTarget::Unspecified,
        };
        let mut transport = ProviderTransport::spawn(&launch).unwrap();
        let mut raw = Vec::new();
        transport.reader.read_to_end(&mut raw).await.unwrap();
        transport.lifetime.exited().await;

        let env = parse_env_output(&raw);
        let leaked: Vec<_> = env.keys().filter(|k| k.starts_with("REX_")).collect();
        assert!(
            leaked.is_empty(),
            "policy {policy:?} leaked REX_* env vars: {leaked:?}"
        );
        assert_eq!(
            env.get("EXPLICIT_KEEP").map(String::as_str),
            Some("yes"),
            "policy {policy:?} must keep explicit non-REX override"
        );
        match policy {
            crate::LaunchEnvPolicy::InheritWithOverrides => {
                assert_eq!(
                    env.get("KEEP_NON_REX_MARKER").map(String::as_str),
                    Some("ok"),
                    "InheritWithOverrides must preserve non-REX inherited env vars"
                );
            }
            crate::LaunchEnvPolicy::ClearAndAllowlist => {
                assert!(
                    !env.contains_key("KEEP_NON_REX_MARKER"),
                    "ClearAndAllowlist must not inherit ambient env vars"
                );
            }
        }
    }
    println!("{SENTINEL}");
}
