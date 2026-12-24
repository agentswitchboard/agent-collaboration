use super::*;
use crate::test_fixtures::id;

fn home() -> ClaudeProfileHome {
    let config_dir = PathBuf::from("/state/accounts/claude/p/config");
    ClaudeProfileHome {
        profile_id: id(1),
        skill_roots: vec![config_dir.join("skills"), config_dir.join("plugins")],
        config_dir,
    }
}

fn spec(auth: ClaudeLaunchAuth) -> ClaudeLaunchSpec {
    build_launch_spec(
        &home(),
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        auth,
    )
    .unwrap()
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

#[test]
fn bare_is_refused_in_every_spelling() {
    for bad in ["--bare", "-bare", "--bare=1"] {
        assert!(matches!(
            assert_no_bare_flag(&["--verbose".to_owned(), bad.to_owned()]),
            Err(Error::BareFlagForbidden)
        ));
    }
    assert_no_bare_flag(&["--barely".to_owned(), "bare".to_owned()]).unwrap();
    assert_no_bare_flag(&[]).unwrap();
}

#[test]
fn every_launch_filters_only_the_conflicts_and_pins_the_profile_auth() {
    let conflicts = [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
        "AWS_BEARER_TOKEN_BEDROCK",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "CODEX_ROUTER_TOKEN",
        "CLAUDE_CONFIG_DIR",
    ];
    let mut configured = conflicts.map(|key| pair(key, "configured-canary")).to_vec();
    configured.push(pair("HOME", "/configured-home"));
    configured.push(pair("NODE_OPTIONS", "--max-old-space-size=512"));
    let mut ambient = conflicts.map(|key| pair(key, "ambient-canary")).to_vec();
    ambient.extend([
        pair("HOME", "/home/user"),
        pair("CLAUDE_CODE_PLUGIN_SEED_DIR", "/other"),
        pair("CLAUDE_CODE_SYNC_PLUGIN_INSTALL", "0"),
        pair("NODE_OPTIONS", "old"),
        pair("SSH_AUTH_SOCK", "/socket"),
        pair("MISE_FOO", "runtime"),
        pair("ANTHROPIC_MODEL", "test-model"),
        pair("AWS_REGION", "test-region"),
        pair("GH_HOST", "example.test"),
    ]);
    for (auth, credential) in [
        (ClaudeLaunchAuth::OAuth, None),
        (
            ClaudeLaunchAuth::SetupToken(HarnessToken::copy_from("fixture").unwrap()),
            Some("CLAUDE_CODE_OAUTH_TOKEN"),
        ),
        (
            ClaudeLaunchAuth::ApiKey(HarnessToken::copy_from("fixture").unwrap()),
            Some("ANTHROPIC_API_KEY"),
        ),
    ] {
        let launch = spec(auth);
        let mut environment = launch
            .launch_environment(&[], &configured, &ambient)
            .unwrap();
        let mut expected = vec![
            pair("HOME", "/home/user"),
            pair("NODE_OPTIONS", "--max-old-space-size=512"),
            pair("SSH_AUTH_SOCK", "/socket"),
            pair("MISE_FOO", "runtime"),
            pair("ANTHROPIC_MODEL", "test-model"),
            pair("AWS_REGION", "test-region"),
            pair("GH_HOST", "example.test"),
            pair("CLAUDE_CONFIG_DIR", "/state/accounts/claude/p/config"),
            pair("CLAUDE_CODE_PLUGIN_SEED_DIR", "/home/user/.claude/plugins"),
            pair("CLAUDE_CODE_SYNC_PLUGIN_INSTALL", "1"),
        ];
        if let Some(name) = credential {
            expected.push(pair("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1"));
            expected.push(pair(name, "fixture"));
        }
        expected.sort();
        environment.sort();
        assert_eq!(environment, expected);
        assert!(matches!(
            launch.launch_environment(&["--bare".to_owned()], &configured, &ambient),
            Err(Error::BareFlagForbidden)
        ));
    }
}

#[test]
fn debug_redacts_values_and_restore_requires_the_complete_environment_policy() {
    let spec = spec(ClaudeLaunchAuth::ApiKey(
        HarnessToken::copy_from("secret-canary").unwrap(),
    ));
    let debug = format!("{spec:?}");
    assert!(!debug.contains("secret-canary"), "{debug}");
    assert!(debug.contains("ANTHROPIC_API_KEY=[redacted]"));
    assert!(spec.matches_home(&home()));
    let mut moved = spec.clone();
    moved
        .env_overrides
        .retain(|(n, _)| n != CLAUDE_CONFIG_DIR_ENV);
    assert!(!moved.matches_home(&home()));
    assert!(moved.launch_environment(&[], &[], &[]).is_err());
    let mut unstripped = spec.clone();
    unstripped
        .strip_env_vars
        .retain(|n| *n != ANTHROPIC_BASE_URL_ENV);
    assert!(!unstripped.matches_home(&home()));
    let mut mismatched = spec.clone();
    mismatched.auth_method = HarnessAuthMethod::OAuth;
    assert!(mismatched.launch_environment(&[], &[], &[]).is_err());
    let mut mixed = spec.clone();
    mixed.env_overrides.push((
        CLAUDE_CODE_OAUTH_TOKEN_ENV.to_owned(),
        Zeroizing::new("sibling".to_owned()),
    ));
    assert!(mixed.launch_environment(&[], &[], &[]).is_err());
    let mut sibling = home();
    sibling.profile_id = id(2);
    assert!(!spec.matches_home(&sibling));
}

#[test]
fn restore_comparison_rejects_missing_or_foreign_skill_roots() {
    let mut launch = spec(ClaudeLaunchAuth::OAuth);
    let mut expected = home();
    let shared = PathBuf::from("/home/user/.agents/skills");
    expected.skill_roots.push(shared.clone());
    assert!(!launch.matches_home(&expected));
    launch.read_only_skill_roots.push(shared);
    assert!(launch.matches_home(&expected));
    launch.read_only_skill_roots.push("/sibling/skills".into());
    assert!(!launch.matches_home(&expected));
}
