//! Antigravity isolates Gemini state in ACP arguments and keeps the real HOME.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use antigravity_account_adapter::AntigravityLaunchSpec;
/// The legacy default launch: the host's own home, inherited environment, and a
/// configured key that a personal OAuth launch must not carry.
fn configured_environment() -> Vec<(String, String)> {
    vec![
        (
            "GEMINI_API_KEY".to_owned(),
            "configured-key-canary".to_owned(),
        ),
        (
            "AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(),
            "0".to_owned(),
        ),
        ("GEMINI_HOME".to_owned(), "/other".to_owned()),
    ]
}

async fn personal_spec(f: &Fixture) -> AntigravityLaunchSpec {
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record("launch", None).await;
    let sessions = [session.clone()];
    runtime
        .select_and_pin_antigravity_session(&f.request(&sessions), &session, None)
        .await
        .unwrap()
        .1
}

async fn antigravity_fixture() -> Fixture {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Antigravity;
    f
}

#[tokio::test]
async fn applying_a_spec_pins_the_profile_home_and_drops_google_credentials() {
    let f = antigravity_fixture().await;
    let spec = personal_spec(&f).await;
    let ambient = [
        ("HOME".to_owned(), "/home/user".to_owned()),
        ("SSH_AUTH_SOCK".to_owned(), "/tmp/agent.sock".to_owned()),
    ];
    let environment = spec
        .launch_environment(&configured_environment(), &ambient)
        .unwrap();
    let value = |name: &str| {
        environment
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(value("HOME").as_deref(), Some("/home/user"));
    assert_eq!(value("GEMINI_HOME"), None);
    assert_eq!(
        spec.arguments,
        [
            "acp",
            "--gemini-dir",
            spec.profile_home.join("gemini").to_str().unwrap(),
            "--app-data-dir",
            "app-data"
        ]
    );
    assert_eq!(
        value("AGY_CLI_FORCE_FILE_TOKEN_STORAGE").as_deref(),
        Some("1")
    );
    assert_eq!(value("SSH_AUTH_SOCK").as_deref(), Some("/tmp/agent.sock"));
    assert_eq!(value("GEMINI_API_KEY"), None);
    assert!(environment.iter().all(|(_, v)| !v.contains("canary")));
    let mut broken = spec;
    broken.arguments[2] = "/sibling/gemini".to_owned();
    assert!(
        broken
            .launch_environment(&configured_environment(), &[])
            .is_err()
    );
}
