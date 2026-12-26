//! The native probe runs the real CLI boundary against a stand-in `claude` script.
use super::*;
use claude_account_adapter::{ClaudeAdapterError, ClaudeCliPort, ClaudeLaunchAuth};
use switchboard_account_contracts::{
    AdapterPortError, AuthProbeResult, HarnessAccountAdapter, LaunchMode,
};
use switchboard_credential_custody::HarnessToken;

const CHILD_MARKER: &str = "CLAUDE_ADAPTER_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 12] = [
    ("ANTHROPIC_API_KEY", "sibling-canary"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9"),
    ("ANTHROPIC_AUTH_TOKEN", "proxy-canary"),
    ("ANTHROPIC_CUSTOM_HEADERS", "headers-canary"),
    ("CLAUDE_CODE_OAUTH_TOKEN", "token-canary"),
    ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1"),
    ("AWS_BEARER_TOKEN_BEDROCK", "bedrock-canary"),
    ("CLAUDE_CODE_USE_BEDROCK", "1"),
    ("CLAUDE_CODE_USE_VERTEX", "1"),
    ("CLAUDE_CODE_USE_FOUNDRY", "1"),
    ("CODEX_ROUTER_TOKEN", "leaked"),
    ("CLAUDE_CONFIG_DIR", "/sibling"),
];
const RETAINED: [(&str, &str); 6] = [
    ("HOME", "/test/home"),
    ("PATH", "/usr/bin:/bin"),
    ("LANG", "C"),
    ("SSH_AUTH_SOCK", "/test/socket"),
    ("GH_HOST", "example.test"),
    ("ANTHROPIC_MODEL", "fixture"),
];

fn assert_isolated(recorded: &[(String, String)], expected_dir: &Path, credential: Option<&str>) {
    let value = |name: &str| {
        recorded
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v.as_str())
    };
    for (name, _) in CANARIES {
        let expected = if Some(name) == credential {
            Some("sealed-fixture")
        } else if name == "CLAUDE_CONFIG_DIR" {
            expected_dir.to_str()
        } else if name == "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST" && credential.is_some() {
            Some("1")
        } else {
            None
        };
        assert_eq!(value(name), expected, "{name}");
    }
    for (name, expected) in RETAINED {
        assert_eq!(value(name), Some(expected), "{name}");
    }
    assert_eq!(
        value("CLAUDE_CODE_PLUGIN_SEED_DIR"),
        Some("/test/home/.claude/plugins")
    );
    assert_eq!(value("CLAUDE_CODE_SYNC_PLUGIN_INSTALL"), Some("1"));
}

#[tokio::test]
async fn probes_preserve_user_env_and_only_use_the_profiles_authentication() {
    let fixture = Fixture::new();
    let ambient = CANARIES
        .into_iter()
        .chain(RETAINED)
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let adapter = fixture.adapter(fixture.custody(), manual_clock(), ambient);
    let secret = HarnessToken::copy_from("sealed-fixture").unwrap();
    for (profile, credential) in [
        (personal(1, 1), None),
        (
            AccountProfile {
                auth_method: HarnessAuthMethod::SetupToken,
                ..personal(2, 1)
            },
            Some("CLAUDE_CODE_OAUTH_TOKEN"),
        ),
        (api_key_profile(3), Some("ANTHROPIC_API_KEY")),
    ] {
        match profile.auth_method {
            HarnessAuthMethod::SetupToken => {
                adapter.seal_setup_token(&profile, &secret).await.unwrap()
            }
            HarnessAuthMethod::ApiKey => adapter.seal_api_key(&profile, &secret).await.unwrap(),
            HarnessAuthMethod::OAuth => {}
        }
        let result = adapter.probe_auth(&profile).await.unwrap();
        if credential.is_some() {
            assert!(matches!(result, AuthProbeResult::Authenticated { .. }));
        } else {
            assert_eq!(result, AuthProbeResult::SignedOut);
        }
        let config = fixture.homes().home_paths(&profile).unwrap().config_dir;
        assert_isolated(&fixture.recorded_env(), &config, credential);
    }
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
        let status = cli
            .probe_auth_status(&config, &ClaudeLaunchAuth::OAuth)
            .await;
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
        async move {
            cli.probe_auth_status(&config, &ClaudeLaunchAuth::OAuth)
                .await
                .map(|_| ())
        }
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
        .env_clear()
        .envs(RETAINED)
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
    assert_isolated(&fixture.recorded_env(), &config, None);
    let epoch = switchboard_account_contracts::DoorEpoch::initial()
        .next()
        .unwrap();
    let spec = adapter
        .launch_spec(&profile, &person(1), epoch, LaunchMode::Create)
        .await
        .unwrap();
    let environment = spec.launch_environment(&[], &[], &ambient).unwrap();
    assert_isolated(&environment, &config, None);
    assert!(matches!(
        adapter
            .launch_spec(&api_key_profile(2), &person(1), epoch, LaunchMode::Create)
            .await,
        Err(AdapterPortError::Unavailable)
    ));
    println!("CLAUDE-AMBIENT-CHILD-OK");
}
