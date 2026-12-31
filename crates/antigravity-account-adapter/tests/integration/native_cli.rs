//! The native probe runs the real CLI boundary against a stand-in `agy` script.
use super::*;
use antigravity_account_adapter::{
    AntigravityAdapterError, AntigravityCliPort, LAUNCH_ENV_ALLOWLIST,
};
use router_clock::ClockNow as _;
use switchboard_account_contracts::{
    AuthProbeResult, DoorEpoch, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::HarnessToken;
use zeroize::Zeroizing;

const CHILD_MARKER: &str = "ANTIGRAVITY_ADAPTER_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 6] = [
    ("GEMINI_API_KEY", "AIza-ambient-canary"),
    ("GOOGLE_API_KEY", "AIza-google-canary"),
    (
        "GOOGLE_APPLICATION_CREDENTIALS",
        "/home/user/adc-canary.json",
    ),
    ("GOOGLE_CLOUD_PROJECT", "ambient-project-canary"),
    ("VERTEX_PROJECT", "ambient-vertex-canary"),
    ("VERTEX_LOCATION", "ambient-location-canary"),
];
/// Variables `/bin/sh` itself exports to the recorder.
const SHELL_ADDED: [&str; 3] = ["PWD", "SHLVL", "_"];
const SEALED: &str = "AIza-sealed-canary";

fn assert_isolated(recorded: &[(String, String)], expected_home: &Path) {
    for (name, value) in recorded {
        assert!(
            LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())
                || SHELL_ADDED.contains(&name.as_str())
                || ["HOME", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "GEMINI_API_KEY"]
                    .contains(&name.as_str()),
            "unexpected child variable {name}"
        );
        assert!(!value.contains("canary") || value == SEALED, "{name}");
    }
    let value = |wanted: &str| {
        recorded
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        value("HOME").map(PathBuf::from).as_deref(),
        Some(expected_home)
    );
    assert_eq!(
        value("AGY_CLI_FORCE_FILE_TOKEN_STORAGE").as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn probes_clear_the_environment_and_pin_the_isolated_home() {
    let fixture = Fixture::new();
    let ambient: Vec<_> = std::env::vars().collect();
    assert!(
        ambient
            .iter()
            .any(|(name, _)| !LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())),
        "the parent must hold variables the child may not inherit"
    );
    let clock = manual_clock();
    let adapter = fixture.adapter(fixture.custody(), &clock, ambient);
    let profile = personal(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    let home = fixture.homes().home_paths(&profile).unwrap().home;
    assert_isolated(&fixture.recorded_env(), &home);
    assert!(
        !fixture
            .recorded_env()
            .iter()
            .any(|(n, _)| n == "GEMINI_API_KEY")
    );
    std::fs::write(fixture.base.join("signed-in"), b"").unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { ref auth_mode, .. } if auth_mode == "google-oauth"
    ));
    std::fs::remove_file(fixture.base.join("signed-in")).unwrap();
    let key = HarnessToken::copy_from(SEALED).unwrap();
    adapter.seal_gemini_api_key(&profile, &key).await.unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { ref auth_mode, .. } if auth_mode == "gemini-api-key"
    ));
    let recorded = fixture.recorded_env();
    assert_isolated(&recorded, &home);
    assert!(recorded.contains(&("GEMINI_API_KEY".to_owned(), SEALED.to_owned())));
}

#[tokio::test]
async fn an_api_key_only_profile_requires_a_recognised_cli_status() {
    let fixture = Fixture::new();
    let adapter = fixture.adapter(fixture.custody(), &manual_clock(), Vec::new());
    let profile = personal(1, 1);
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
    let adapter = fixture.adapter(fixture.custody(), &clock, Vec::new());
    let profile = personal(1, 1);
    std::fs::write(
        fixture.base.join("usage.json"),
        br#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2030-01-07T00:00:00Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.5,"reset_time":"2030-01-01T05:00:00Z"}]}]}}}"#,
    )
    .unwrap();
    let health = adapter.probe_quota(&profile).await.unwrap();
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
        let label = match cli.probe_auth_status(&home, &[]).await {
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
        missing.probe_auth_status(&home, &[]).await,
        Err(AntigravityAdapterError::CliUnavailable)
    ));
    let cli = fixture.cli(fixture.fake_agy(), &clock, Vec::new());
    for protected in ["HOME", "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "lower"] {
        let redirect = [(protected.to_owned(), Zeroizing::new("/x".to_owned()))];
        assert!(matches!(
            cli.probe_auth_status(&home, &redirect).await,
            Err(AntigravityAdapterError::InvalidLeaseVariable)
        ));
    }
    assert!(
        cli.probe_auth_status(Path::new("relative"), &[])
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
        async move { cli.probe_auth_status(&home, &[]).await.map(|_| ()) }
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
    let profile = personal(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    let home = fixture.homes().home_paths(&profile).unwrap().home;
    assert_isolated(&fixture.recorded_env(), &home);
    let epoch = DoorEpoch::initial().next().unwrap();
    let spec = adapter
        .launch_spec_for_requester(&profile, &person(1), epoch, LaunchMode::Create)
        .await
        .unwrap();
    let environment = spec.launch_environment(&[], &ambient).unwrap();
    assert!(environment.iter().all(|(name, value)| {
        !name.starts_with("GOOGLE_")
            && !name.starts_with("VERTEX_")
            && name != "GEMINI_API_KEY"
            && !value.contains("canary")
    }));
    // A commercial profile with a held vault seam never falls back to the ambient key.
    assert!(matches!(
        adapter
            .launch_spec_for_requester(&commercial(2), &person(9), epoch, LaunchMode::Create)
            .await,
        Err(AntigravityAdapterError::VaultSeamUnavailable)
    ));
    assert!(
        adapter
            .launch_spec(&commercial(2), epoch, LaunchMode::Create)
            .await
            .is_err()
    );
    assert_eq!(
        adapter.probe_auth(&commercial(2)).await.unwrap(),
        AuthProbeResult::Unavailable
    );
    println!("ANTIGRAVITY-AMBIENT-CHILD-OK");
}
