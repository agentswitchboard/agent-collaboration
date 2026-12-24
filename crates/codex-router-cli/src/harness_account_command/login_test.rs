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
