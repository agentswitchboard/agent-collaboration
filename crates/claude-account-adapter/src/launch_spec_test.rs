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

fn spec(credentials: Vec<(String, Zeroizing<String>)>) -> Result<ClaudeLaunchSpec, Error> {
    build_launch_spec(
        &home(),
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        ClaudeCredentialSource::PersonalSetupToken,
        credentials,
    )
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
fn the_environment_drops_proxy_and_foreign_credentials_and_pins_the_directory() {
    let spec = spec(vec![(
        CLAUDE_CODE_OAUTH_TOKEN_ENV.to_owned(),
        Zeroizing::new("sealed-canary".to_owned()),
    )])
    .unwrap();
    let configured = [
        pair(ANTHROPIC_BASE_URL_ENV, "http://127.0.0.1:1/anthropic"),
        pair(ANTHROPIC_AUTH_TOKEN_ENV, "router-token-canary"),
        pair(ANTHROPIC_API_KEY_ENV, "configured-key-canary"),
        pair(CLAUDE_CONFIG_DIR_ENV, "/home/user/.claude"),
        pair(CLAUDE_CODE_OAUTH_TOKEN_ENV, "other-profile-canary"),
        pair("CLAUDE_CODE_EXECUTABLE", "/opt/claude"),
        pair("NODE_OPTIONS", "--max-old-space-size=512"),
    ];
    let ambient = [
        pair("PATH", "/usr/bin"),
        pair("HOME", "/home/user"),
        pair(ANTHROPIC_API_KEY_ENV, "ambient-key-canary"),
        pair("AWS_SECRET_ACCESS_KEY", "ambient-aws-canary"),
    ];
    let environment = spec.launch_environment(&[], &configured, &ambient).unwrap();
    let mut names: Vec<_> = environment.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            CLAUDE_CODE_EXECUTABLE_FIXTURE,
            CLAUDE_CODE_OAUTH_TOKEN_ENV,
            CLAUDE_CONFIG_DIR_ENV,
            "HOME",
            "NODE_OPTIONS",
            "PATH"
        ]
    );
    let value = |name: &str| {
        environment
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(
        value(CLAUDE_CONFIG_DIR_ENV),
        Some("/state/accounts/claude/p/config")
    );
    assert_eq!(value(CLAUDE_CODE_OAUTH_TOKEN_ENV), Some("sealed-canary"));
    assert!(
        !environment
            .iter()
            .any(|(_, v)| v.contains("canary") && v != "sealed-canary")
    );
    assert!(matches!(
        spec.launch_environment(&["--bare".to_owned()], &configured, &ambient),
        Err(Error::BareFlagForbidden)
    ));
}

const CLAUDE_CODE_EXECUTABLE_FIXTURE: &str = "CLAUDE_CODE_EXECUTABLE";

#[test]
fn credentials_cannot_redirect_the_directory_and_debug_redacts_values() {
    for bad in [
        CLAUDE_CONFIG_DIR_ENV,
        "lower_case",
        "",
        "1LEADING_DIGIT",
        "WITH=EQUALS",
    ] {
        assert!(matches!(
            spec(vec![(bad.to_owned(), Zeroizing::new("/tmp/x".to_owned()))]),
            Err(Error::InvalidLeaseVariable)
        ));
    }
    let duplicate = vec![
        ("A".to_owned(), Zeroizing::new("1".to_owned())),
        ("A".to_owned(), Zeroizing::new("2".to_owned())),
    ];
    assert!(spec(duplicate).is_err());
    let spec = spec(vec![(
        ANTHROPIC_API_KEY_ENV.to_owned(),
        Zeroizing::new("secret-canary".to_owned()),
    )])
    .unwrap();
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
    let mut sibling = home();
    sibling.profile_id = id(2);
    assert!(!spec.matches_home(&sibling));
}

#[test]
fn ambient_filter_keeps_only_the_allowlist() {
    let kept = filter_launch_allowlist([
        pair("PATH", "/bin"),
        pair("TMPDIR", "/tmp"),
        pair(ANTHROPIC_BASE_URL_ENV, "http://proxy"),
        pair("CARGO_HOME", "/cargo"),
        pair("REX_BLOCK", "block:1"),
        pair("REX_SERVER", "unix:///tmp/rex.sock"),
        pair("REX_SESSION", "session:1"),
        pair("REX_APP", "rex"),
    ]);
    assert_eq!(kept, vec![pair("PATH", "/bin"), pair("TMPDIR", "/tmp")]);
    let spec = spec(Vec::new()).unwrap();
    let environment = spec
        .launch_environment(
            &[],
            &[],
            &[
                pair("PATH", "/bin"),
                pair("REX_BLOCK", "block:1"),
                pair("REX_SERVER", "unix:///tmp/rex.sock"),
                pair("REX_SESSION", "session:1"),
                pair("REX_APP", "rex"),
            ],
        )
        .unwrap();
    assert!(
        environment
            .iter()
            .all(|(name, _)| !name.starts_with("REX_"))
    );
}

/// A credential source cannot redirect the isolated directory or any variable the
/// Host controls, whatever its value; an unprotected variable still passes.
#[test]
fn credentials_never_override_the_directory_or_host_controlled_variables() {
    for name in [
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "PATH",
        "TMPDIR",
        "CLAUDE_CODE_EXECUTABLE",
        "LANG",
        "LC_ALL",
        "TERM",
    ] {
        let refused = spec(vec![(
            name.to_owned(),
            Zeroizing::new("/home/user".to_owned()),
        )]);
        assert!(
            matches!(refused, Err(Error::InvalidLeaseVariable)),
            "{name}: {refused:?}"
        );
    }
    let allowed = spec(vec![(
        "AWS_SESSION_TOKEN".to_owned(),
        Zeroizing::new("sts".to_owned()),
    )])
    .unwrap();
    assert_eq!(allowed.override_value("AWS_SESSION_TOKEN"), Some("sts"));
    assert_eq!(
        allowed.override_value("CLAUDE_CONFIG_DIR"),
        home().config_dir.to_str()
    );
}
