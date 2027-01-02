use super::*;
use switchboard_account_contracts::AccountProfileId;

#[tokio::test]
async fn login_child_receives_managed_home_without_ambient_credentials() {
    const CHILD: &str = "SWITCHBOARD_LOGIN_ENV_TEST";
    const KEYS: [&str; 3] = ["OPENAI_API_KEY", "OPENAI_BASE_URL", "CODEX_API_KEY"];
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(std::env::var("CODEX_HOME").unwrap(), "managed-canary");
        for name in KEYS {
            assert!(std::env::var_os(name).is_none(), "{name} survived login");
        }
        println!("SWITCHBOARD_LOGIN_ENV_OK");
        return;
    }
    let profile = ProfileHomeSpec {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        kind: ProfileHomeKind::ManagedIsolated,
        root_dir: "managed-canary".into(),
        socket_path: "unused.sock".into(),
    };
    let spec = codex_account_adapter::build_launch_spec(
        &std::env::current_exe().unwrap(),
        &profile,
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        false,
    );
    let selector = format!(
        "{}::login_child_receives_managed_home_without_ambient_credentials",
        module_path!().split_once("::").unwrap().1
    );
    let mut child = Command::new(&spec.executable);
    child
        .args(["--exact", &selector, "--nocapture"])
        .env_clear()
        .env(CHILD, "yes")
        .env("CODEX_HOME", "ambient-canary");
    for key in KEYS {
        child.env(key, "synthetic-canary");
    }
    apply_login_environment(&mut child, &spec);
    let received = child.output().await.unwrap();
    assert!(received.status.success());
    assert!(
        String::from_utf8(received.stdout)
            .unwrap()
            .contains("SWITCHBOARD_LOGIN_ENV_OK")
    );
}

const LOGIN_REX_CHILD_ENV: &str = "SWITCHBOARD_LOGIN_REX_STRIP_CHILD";
const LOGIN_REX_SENTINEL: &str = "REX_STRIP_LOGIN_VERIFIED";

fn login_child_selector(test_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{relative}::{test_name}")
}

#[test]
fn login_child_strips_inherited_and_explicit_rex_vars() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(login_child_selector("rex_strip_login_child_entrypoint"))
        .arg("--nocapture")
        .env(LOGIN_REX_CHILD_ENV, "1")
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
        stdout.contains(LOGIN_REX_SENTINEL),
        "child entrypoint did not emit verification sentinel:\n{stdout}"
    );
}

#[tokio::test]
async fn rex_strip_login_child_entrypoint() {
    use std::collections::BTreeMap;

    if std::env::var_os(LOGIN_REX_CHILD_ENV).is_none() {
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
            "parent harness must inherit {key}"
        );
    }
    assert_eq!(std::env::var("KEEP_NON_REX_MARKER").as_deref(), Ok("ok"));

    let profile = ProfileHomeSpec {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        kind: ProfileHomeKind::ManagedIsolated,
        root_dir: "managed-canary".into(),
        socket_path: "unused.sock".into(),
    };
    let spec = codex_account_adapter::build_launch_spec(
        &PathBuf::from("/usr/bin/env"),
        &profile,
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        false,
    );
    let mut cmd = Command::new(&spec.executable);
    cmd.env("REX_EXPLICIT", "leak")
        .env("OPENAI_API_KEY", "synthetic-canary");
    apply_login_environment(&mut cmd, &spec);
    let output = cmd.output().await.unwrap();
    assert!(output.status.success());

    let env: BTreeMap<String, String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
        })
        .collect();
    let leaked: Vec<_> = env.keys().filter(|k| k.starts_with("REX_")).collect();
    assert!(
        leaked.is_empty(),
        "apply_login_environment leaked REX_* env vars: {leaked:?}"
    );
    assert!(!env.contains_key("OPENAI_API_KEY"));
    assert_eq!(
        env.get("CODEX_HOME").map(String::as_str),
        Some("managed-canary")
    );
    assert_eq!(
        env.get("KEEP_NON_REX_MARKER").map(String::as_str),
        Some("ok")
    );
    println!("{LOGIN_REX_SENTINEL}");
}
