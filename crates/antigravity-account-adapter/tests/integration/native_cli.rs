//! The native probe runs the real CLI boundary against a stand-in `agy` script.
use super::*;
use antigravity_account_adapter::{AntigravityAdapterError, AntigravityCliPort};
use switchboard_account_contracts::{
    AdapterPortError, AuthProbeResult, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::HarnessToken;

const CHILD_MARKER: &str = "ANTIGRAVITY_ADAPTER_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 7] = [
    ("GEMINI_API_KEY", "AIza-ambient-canary"),
    ("GOOGLE_API_KEY", "AIza-google-canary"),
    ("GOOGLE_GEMINI_BASE_URL", "google-canary"),
    ("GOOGLE_GENAI_USE_VERTEXAI", "vertex-canary"),
    ("GOOGLE_VERTEX_BASE_URL", "vertex-base-canary"),
    ("CODEX_ROUTER_TOKEN", "router-canary"),
    ("GEMINI_HOME", "state-canary"),
];
const SEALED: &str = "AIza-sealed-canary";

fn assert_isolated(fixture: &Fixture, profile: &AccountProfile, expected_args: &str) {
    let recorded = fixture.recorded_env();
    for (name, value) in CANARIES {
        assert!(
            !recorded.contains(&(name.to_owned(), value.to_owned())),
            "{name}"
        );
    }
    let contains =
        |name: &str, value: &str| recorded.contains(&(name.to_owned(), value.to_owned()));
    let paths = fixture.homes().home_paths(profile).unwrap();
    let probe = paths.home.join(".probe-home");
    assert!(contains("HOME", probe.to_str().unwrap()));
    assert!(contains("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1"));
    assert_eq!(
        probe
            .join(".gemini/antigravity-cli")
            .canonicalize()
            .unwrap(),
        paths.app_data_dir
    );
    assert!(contains("MISE_TOOL", "keep"));
    match profile.auth_method {
        HarnessAuthMethod::OAuth => {
            assert!(!recorded.iter().any(|(name, _)| name == "GEMINI_API_KEY"));
        }
        HarnessAuthMethod::ApiKey => assert!(contains("GEMINI_API_KEY", SEALED)),
        HarnessAuthMethod::SetupToken => panic!("unsupported profile"),
    }
    let args = std::fs::read_to_string(fixture.base.join("probe-args")).unwrap();
    assert_eq!(args, expected_args);
}

#[tokio::test]
async fn status_reads_only_its_own_profile_through_the_probe_home() {
    let fixture = Fixture::new();
    let ambient = vec![
        ("HOME".into(), "/home/user".into()),
        ("MISE_TOOL".into(), "keep".into()),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
    ];
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, ambient);
    let profile = oauth_profile(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    assert_isolated(&fixture, &profile, "login\n--status\n");
    assert!(
        !fixture
            .recorded_env()
            .iter()
            .any(|(n, _)| n == "GEMINI_API_KEY")
    );
    let token = fixture
        .homes()
        .home_paths(&profile)
        .unwrap()
        .app_data_dir
        .join("antigravity-oauth-token");
    std::fs::write(&token, b"synthetic").unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { ref auth_mode, .. } if auth_mode == "google-oauth"
    ));
    assert_eq!(
        adapter.probe_auth(&oauth_profile(3, 1)).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    assert_eq!(std::fs::read(&token).unwrap(), b"synthetic");
    let profile = api_key_profile(2);
    let key = HarnessToken::copy_from(SEALED).unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { ref auth_mode, .. } if auth_mode == "gemini-api-key"
    ));
    assert_isolated(&fixture, &profile, "login\n--status\n");
}

#[tokio::test]
async fn an_api_key_only_profile_requires_a_recognised_cli_status() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter(fixture.custody(), &manual_clock(), Vec::new());
    let profile = api_key_profile(1);
    let key = HarnessToken::copy_from(SEALED).unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { auth_mode, .. } if auth_mode == "gemini-api-key"
    ));

    fixture.script(
        "agy",
        "echo 'Error: not signed in; unexpected crash' >&2; exit 1",
    );
    assert!(matches!(
        adapter.probe_auth_status(&profile).await,
        Err(AntigravityAdapterError::InvalidProbeOutput { .. })
    ));
}

#[tokio::test]
async fn native_usage_is_parsed_and_bad_reports_are_refused() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let ambient = vec![
        ("HOME".into(), "/home/user".into()),
        ("MISE_TOOL".into(), "keep".into()),
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
    ];
    let adapter = fixture.adapter(fixture.custody(), &clock, ambient);
    let profile = oauth_profile(1, 1);
    std::fs::write(
        fixture.base.join("usage.json"),
        br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2030-01-07T00:00:00Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.5,"reset_time":"2030-01-01T05:00:00Z"}]}]}}}"#,
    )
    .unwrap();
    let health = adapter.probe_quota(&profile).await.unwrap();
    assert_isolated(&fixture, &profile, "usage\n--json\n");
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(health.observed_at_ms, clock.utc_now().timestamp_millis());
    assert!(
        health
            .windows
            .iter()
            .any(|w| w.exhausted() && w.resets_at_ms == Some(1_893_974_400_000))
    );
    std::fs::write(
        fixture.base.join("usage.json"),
        br#"{"groups":[{"buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":1.5}]}]}"#,
    )
    .unwrap();
    assert!(adapter.probe_quota(&profile).await.is_err());
}

#[tokio::test]
async fn crashes_unknown_output_and_missing_binaries_are_refused() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let home = fixture.base.join("home");
    for (name, body, expected) in [
        (
            "unknown-flag",
            "echo 'Error: unknown flag: --status' >&2; exit 1",
            "invalid",
        ),
        ("garbage", "echo 'Logged in, probably'", "invalid"),
        (
            "principal-on-failure",
            "echo 'Signed in as x (Google OAuth)'; exit 1",
            "invalid",
        ),
        ("segfault", "exit 139", "unavailable"),
        ("signed-out-exit-zero", "echo 'not signed in'", "signed-out"),
    ] {
        let cli = fixture.cli(fixture.script(name, body), &clock, Vec::new());
        let label = match cli.probe_auth_status(&home, None).await {
            Ok(None) => "signed-out",
            Ok(Some(_)) => "signed-in",
            Err(AntigravityAdapterError::InvalidProbeOutput { .. }) => "invalid",
            Err(AntigravityAdapterError::CliUnavailable) => "unavailable",
            Err(other) => panic!("{name}: unexpected {other:?}"),
        };
        assert_eq!(label, expected, "{name}");
    }
    let missing = fixture.cli(fixture.base.join("missing"), &clock, Vec::new());
    assert!(matches!(
        missing.probe_auth_status(&home, None).await,
        Err(AntigravityAdapterError::CliUnavailable)
    ));
    let cli = fixture.cli(fixture.fake_agy(), &clock, Vec::new());
    assert!(
        cli.probe_auth_status(Path::new("relative"), None)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn the_injected_clock_bounds_a_hung_probe() {
    let fixture = Fixture::new();
    let clock = manual_clock();
    let cli = Arc::new(NativeAntigravityCli::new(
        fixture.script("hung", "exec /bin/sleep 600"),
        port(&clock),
        Duration::from_secs(5),
        Vec::new(),
    ));
    let home = fixture.base.join("home");
    let probe = tokio::spawn({
        let cli = cli.clone();
        async move { cli.probe_auth_status(&home, None).await.map(|_| ()) }
    });
    while clock.active_waits().is_empty() {
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        probe.await.unwrap(),
        Err(AntigravityAdapterError::CliTimedOut)
    ));
}

/// The parent re-runs this binary with ambient Google credentials set, so the child
/// process holds them for real.
#[test]
fn ambient_google_credentials_never_reach_an_agy_child() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &child_selector(module_path!(), "ambient_child"),
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", "/home/user")
        .env("MISE_TOOL", "keep")
        .env(CHILD_MARKER, "1")
        .envs(CANARIES)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("test result: ok. 1 passed;"), "{stdout}");
    assert!(stdout.contains("ANTIGRAVITY-AMBIENT-CHILD-OK"), "{stdout}");
}

#[tokio::test]
async fn ambient_child() {
    if std::env::var_os(CHILD_MARKER).is_none() {
        return;
    }
    for (name, value) in CANARIES {
        assert_eq!(
            std::env::var(name).unwrap(),
            value,
            "the child must hold {name}"
        );
    }
    let fixture = Fixture::new();
    let ambient: Vec<_> = std::env::vars().collect();
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, ambient.clone());
    let profile = oauth_profile(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    assert_isolated(&fixture, &profile, "login\n--status\n");
    let epoch = DoorEpoch::initial().next().unwrap();
    let spec = adapter
        .launch_spec(&profile, &person(1), epoch, LaunchMode::Create)
        .await
        .unwrap();
    let environment = spec.launch_environment(&[], &ambient).unwrap();
    assert!(
        CANARIES
            .iter()
            .all(|(conflict, _)| !environment.iter().any(|(name, _)| name == conflict))
    );
    assert!(environment.contains(&("HOME".to_owned(), "/home/user".to_owned())));
    assert!(matches!(
        adapter
            .launch_spec(&api_key_profile(2), &person(1), epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
    assert_eq!(
        adapter.probe_auth(&api_key_profile(2)).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    println!("ANTIGRAVITY-AMBIENT-CHILD-OK");
}
