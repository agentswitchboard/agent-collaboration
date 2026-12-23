//! The native probe runs the real CLI boundary against a stand-in `claude` script.
use super::*;
use claude_account_adapter::{ClaudeAdapterError, ClaudeCliPort, LAUNCH_ENV_ALLOWLIST};
use switchboard_account_contracts::{AuthProbeResult, HarnessAccountAdapter, LaunchMode};
use switchboard_credential_custody::HarnessToken;
use zeroize::Zeroizing;

const CHILD_MARKER: &str = "CLAUDE_ADAPTER_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 3] = [
    ("ANTHROPIC_API_KEY", "sk-ant-ambient-canary"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:19999/anthropic"),
    ("ANTHROPIC_AUTH_TOKEN", "router-token-canary"),
];
/// Variables `/bin/sh` itself exports to the recorder.
const SHELL_ADDED: [&str; 3] = ["PWD", "SHLVL", "_"];

fn assert_isolated(recorded: &[(String, String)], expected_dir: &Path) {
    for (name, value) in recorded {
        assert!(
            LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())
                || SHELL_ADDED.contains(&name.as_str())
                || name == "CLAUDE_CONFIG_DIR"
                || name == "CLAUDE_CODE_OAUTH_TOKEN",
            "unexpected child variable {name}"
        );
        assert!(
            !value.contains("canary") || value == "sk-ant-oat-sealed-canary",
            "{name}"
        );
    }
    let config = recorded
        .iter()
        .find(|(name, _)| name == "CLAUDE_CONFIG_DIR")
        .map(|(_, value)| PathBuf::from(value));
    assert_eq!(config.as_deref(), Some(expected_dir));
}

#[tokio::test]
async fn probes_clear_the_environment_and_report_the_isolated_directory() {
    let fixture = Fixture::new();
    let ambient: Vec<_> = std::env::vars().collect();
    assert!(
        ambient
            .iter()
            .any(|(name, _)| !LAUNCH_ENV_ALLOWLIST.contains(&name.as_str())),
        "the parent must hold variables the child may not inherit"
    );
    let adapter = fixture.adapter(fixture.custody(), manual_clock(), ambient);
    let profile = personal(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    let config = fixture.homes().home_paths(&profile).unwrap().config_dir;
    assert_isolated(&fixture.recorded_env(), &config);
    let token = HarnessToken::copy_from("sk-ant-oat-sealed-canary").unwrap();
    adapter.seal_setup_token(&profile, &token).await.unwrap();
    assert!(matches!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::Authenticated { .. }
    ));
    let recorded = fixture.recorded_env();
    assert_isolated(&recorded, &config);
    assert!(recorded.contains(&(
        "CLAUDE_CODE_OAUTH_TOKEN".to_owned(),
        "sk-ant-oat-sealed-canary".to_owned()
    )));
}

#[tokio::test]
async fn a_probe_reporting_another_directory_or_bad_json_is_refused() {
    let fixture = Fixture::new();
    let liar = fixture.base.join("liar");
    std::fs::write(
        &liar,
        "#!/bin/sh\nprintf '{\"loggedIn\":false,\"authMethod\":\"none\",\"apiProvider\":\"firstParty\",\"configDirectory\":\"/home/user/.claude\"}'\n",
    )
    .unwrap();
    private(&liar);
    let garbage = fixture.base.join("garbage");
    std::fs::write(&garbage, "#!/bin/sh\necho 'Not logged in'\n").unwrap();
    private(&garbage);
    let config = fixture.base.join("config");
    for (script, expected) in [
        (liar, "mismatch"),
        (garbage, "malformed"),
        (fixture.base.join("missing"), "unavailable"),
    ] {
        let cli = NativeClaudeCli::new(script, manual_clock(), Duration::from_secs(5), Vec::new());
        let status = cli.probe_auth_status(&config, &[]).await;
        let observed = match status {
            Ok(status) => status.check_config_directory(&config).map(|()| "accepted"),
            Err(error) => Err(error),
        };
        let label = match observed {
            Err(ClaudeAdapterError::ConfigDirectoryMismatch) => "mismatch",
            Err(ClaudeAdapterError::MalformedAuthStatus { .. }) => "malformed",
            Err(ClaudeAdapterError::CliUnavailable) => "unavailable",
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(label, expected);
    }
    let cli = NativeClaudeCli::new(
        fixture.fake_claude(),
        manual_clock(),
        Duration::from_secs(5),
        Vec::new(),
    );
    // The probe applies the same guard as a launch: neither the isolated directory
    // nor any Host-controlled variable can be redirected, and the CLI never runs.
    let record = fixture.base.join("probe-env");
    let _ = std::fs::remove_file(&record);
    for name in [
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "PATH",
        "CLAUDE_CODE_EXECUTABLE",
    ] {
        let redirect = [
            (
                "ANTHROPIC_API_KEY".to_owned(),
                Zeroizing::new("k".to_owned()),
            ),
            (name.to_owned(), Zeroizing::new("/x".to_owned())),
        ];
        assert!(
            matches!(
                cli.probe_auth_status(&config, &redirect).await,
                Err(ClaudeAdapterError::InvalidLeaseVariable)
            ),
            "{name}"
        );
        assert!(!record.exists(), "{name}: the CLI ran");
    }
}

#[tokio::test]
async fn the_injected_clock_bounds_a_hung_probe() {
    let fixture = Fixture::new();
    let hung = fixture.base.join("hung");
    std::fs::write(&hung, "#!/bin/sh\nexec /bin/sleep 600\n").unwrap();
    private(&hung);
    let clock = manual_clock();
    let cli = Arc::new(NativeClaudeCli::new(
        hung,
        clock.clone(),
        Duration::from_secs(5),
        Vec::new(),
    ));
    let config = fixture.base.join("config");
    let probe = tokio::spawn({
        let cli = cli.clone();
        async move { cli.probe_auth_status(&config, &[]).await.map(|_| ()) }
    });
    while clock.active_waits().is_empty() {
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_secs(5)).unwrap();
    assert!(matches!(
        probe.await.unwrap(),
        Err(ClaudeAdapterError::CliTimedOut)
    ));
}

/// The parent re-runs this binary with ambient Anthropic variables set, so the
/// child process holds them for real.
#[test]
fn ambient_anthropic_variables_never_reach_a_claude_child() {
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
    assert!(stdout.contains("CLAUDE-AMBIENT-CHILD-OK"), "{stdout}");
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
    let adapter = fixture.adapter(fixture.custody(), manual_clock(), ambient.clone());
    let profile = personal(1, 1);
    assert_eq!(
        adapter.probe_auth(&profile).await.unwrap(),
        AuthProbeResult::SignedOut
    );
    let config = fixture.homes().home_paths(&profile).unwrap().config_dir;
    assert_isolated(&fixture.recorded_env(), &config);
    let epoch = switchboard_account_contracts::DoorEpoch::initial()
        .next()
        .unwrap();
    let spec = adapter
        .launch_spec_for_requester(&profile, &person(1), epoch, LaunchMode::Create)
        .await
        .unwrap();
    let environment = spec.launch_environment(&[], &[], &ambient).unwrap();
    assert!(
        environment
            .iter()
            .all(|(name, value)| !name.starts_with("ANTHROPIC_") && !value.contains("canary"))
    );
    // A commercial profile with no vault seam never falls back to the ambient key.
    assert!(matches!(
        adapter
            .launch_spec_for_requester(&commercial(2), &person(9), epoch, LaunchMode::Create)
            .await,
        Err(ClaudeAdapterError::VaultSeamUnavailable)
    ));
    assert!(
        adapter
            .launch_spec(&commercial(2), epoch, LaunchMode::Create)
            .await
            .is_err()
    );
    println!("CLAUDE-AMBIENT-CHILD-OK");
}
