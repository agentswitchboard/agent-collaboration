use super::*;
use crate::test_fixtures::id;
use std::path::Path;

fn home() -> AntigravityProfileHome {
    let home = PathBuf::from("/state/accounts/antigravity/p/home");
    let app_data_dir = home.join(".gemini/antigravity-cli");
    AntigravityProfileHome {
        profile_id: id(1),
        skill_roots: vec![app_data_dir.join("skills"), app_data_dir.join("plugins")],
        gemini_dir: home.join(".gemini"),
        app_data_dir,
        home,
    }
}

const RELATIVE: &str = "../../state/accounts/antigravity/p/home/.gemini/antigravity-cli";

fn spec(credentials: Vec<(String, Zeroizing<String>)>) -> Result<AntigravityLaunchSpec, Error> {
    build_launch_spec(
        &home(),
        Path::new("/home/user/.gemini"),
        RELATIVE.to_owned(),
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        AntigravityCredentialSource::PersonalOAuthLogin,
        credentials,
    )
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

#[test]
fn arguments_name_the_host_gemini_directory_and_the_relative_profile_data() {
    let spec = spec(Vec::new()).unwrap();
    assert_eq!(
        spec.arguments,
        [
            "acp",
            "--process-per-session",
            "--gemini-dir",
            "/home/user/.gemini",
            "--app-data-dir",
            RELATIVE,
            "--disable-telemetry",
            "--log-file",
            "/state/accounts/antigravity/p/home/acp.log",
        ]
    );
    assert_eq!(
        spec.override_value(HOME_ENV),
        Some("/state/accounts/antigravity/p/home")
    );
    assert_eq!(
        spec.override_value(AGY_FORCE_FILE_TOKEN_STORAGE_ENV),
        Some("1")
    );
    assert_eq!(
        spec.env_overrides.last().map(|(n, _)| n.as_str()),
        Some(AGY_FORCE_FILE_TOKEN_STORAGE_ENV)
    );
}

#[test]
fn a_personal_oauth_environment_drops_every_ambient_and_configured_google_credential() {
    let spec = spec(Vec::new()).unwrap();
    let configured = [
        pair(HOME_ENV, "/home/user"),
        pair(AGY_FORCE_FILE_TOKEN_STORAGE_ENV, "0"),
        pair(GEMINI_API_KEY_ENV, "configured-key-canary"),
        pair("GOOGLE_GENAI_USE_VERTEXAI", "true"),
        pair("XDG_CONFIG_HOME", "/home/user/.config"),
    ];
    let ambient = [
        pair("PATH", "/usr/bin"),
        pair("HOME", "/home/user"),
        pair("SSH_AUTH_SOCK", "/tmp/agent.sock"),
        pair(GEMINI_API_KEY_ENV, "ambient-gemini-canary"),
        pair(GOOGLE_API_KEY_ENV, "ambient-google-canary"),
        pair(
            GOOGLE_APPLICATION_CREDENTIALS_ENV,
            "/home/user/adc-canary.json",
        ),
        pair("GOOGLE_CLOUD_PROJECT", "ambient-project-canary"),
        pair("VERTEX_PROJECT", "ambient-vertex-canary"),
        pair("VERTEX_LOCATION", "us-central1-canary"),
        pair("AWS_SECRET_ACCESS_KEY", "ambient-aws-canary"),
    ];
    let environment = spec.launch_environment(&configured, &ambient).unwrap();
    let mut names: Vec<_> = environment.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            AGY_FORCE_FILE_TOKEN_STORAGE_ENV,
            HOME_ENV,
            "PATH",
            "SSH_AUTH_SOCK",
            "XDG_CONFIG_HOME"
        ]
    );
    let value = |name: &str| {
        environment
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(value(HOME_ENV), Some("/state/accounts/antigravity/p/home"));
    assert_eq!(value(AGY_FORCE_FILE_TOKEN_STORAGE_ENV), Some("1"));
    assert!(environment.iter().all(|(_, v)| !v.contains("canary")));
}

#[test]
fn credentials_cannot_move_the_home_or_storage_and_debug_redacts_values() {
    for bad in [
        HOME_ENV,
        AGY_FORCE_FILE_TOKEN_STORAGE_ENV,
        "lower_case",
        "",
        "1LEADING_DIGIT",
        "WITH=EQUALS",
    ] {
        assert!(
            matches!(
                spec(vec![(bad.to_owned(), Zeroizing::new("/tmp/x".to_owned()))]),
                Err(Error::InvalidLeaseVariable)
            ),
            "{bad}"
        );
    }
    let duplicate = vec![
        ("A".to_owned(), Zeroizing::new("1".to_owned())),
        ("A".to_owned(), Zeroizing::new("2".to_owned())),
    ];
    assert!(spec(duplicate).is_err());
    let spec = spec(vec![(
        GEMINI_API_KEY_ENV.to_owned(),
        Zeroizing::new("secret-canary".to_owned()),
    )])
    .unwrap();
    let debug = format!("{spec:?}");
    assert!(!debug.contains("secret-canary"), "{debug}");
    assert!(debug.contains("GEMINI_API_KEY=[redacted]"));
    // The profile's own key is applied after stripping removed every other one.
    let environment = spec
        .launch_environment(&[pair(GEMINI_API_KEY_ENV, "configured-canary")], &[])
        .unwrap();
    assert!(environment.contains(&pair(GEMINI_API_KEY_ENV, "secret-canary")));
    assert!(!environment.contains(&pair(GEMINI_API_KEY_ENV, "configured-canary")));
    assert!(spec.matches_home(&home()));
    let mut moved = spec.clone();
    moved.env_overrides.retain(|(n, _)| n != HOME_ENV);
    assert!(!moved.matches_home(&home()));
    assert!(moved.launch_environment(&[], &[]).is_err());
    let mut unpinned = spec.clone();
    unpinned
        .env_overrides
        .retain(|(n, _)| n != AGY_FORCE_FILE_TOKEN_STORAGE_ENV);
    assert!(!unpinned.matches_home(&home()));
    let mut unstripped = spec.clone();
    unstripped
        .strip_env_vars
        .retain(|n| *n != GEMINI_API_KEY_ENV);
    assert!(!unstripped.matches_home(&home()));
    let mut redirected = spec.clone();
    redirected.app_data_dir_relative = "../elsewhere".to_owned();
    assert!(!redirected.matches_home(&home()));
    let mut sibling = home();
    sibling.profile_id = id(2);
    assert!(!spec.matches_home(&sibling));
}

#[test]
fn ambient_filter_keeps_only_the_allowlist() {
    let kept = filter_launch_allowlist([
        pair("PATH", "/bin"),
        pair("TMPDIR", "/tmp"),
        pair("HOME", "/home/user"),
        pair(GEMINI_API_KEY_ENV, "key"),
        pair("XDG_CONFIG_HOME", "/cfg"),
    ]);
    assert_eq!(kept, vec![pair("PATH", "/bin"), pair("TMPDIR", "/tmp")]);
    for name in [
        "GOOGLE_ANYTHING",
        "VERTEX_ANYTHING",
        "REX_BLOCK",
        "REX_SERVER",
        "REX_SESSION",
        "REX_APP",
        "REX_CUSTOM",
        GEMINI_API_KEY_ENV,
        HOME_ENV,
    ] {
        assert!(is_stripped_variable(name), "{name}");
    }
    assert!(!is_stripped_variable("PATH"));
}

#[test]
fn rex_variables_are_stripped_from_ambient_and_configured_sources() {
    let spec = spec(Vec::new()).unwrap();
    let configured = [
        pair("REX_BLOCK", "block:configured"),
        pair("REX_SERVER", "unix:///tmp/rex.sock"),
        pair("XDG_CONFIG_HOME", "/home/user/.config"),
    ];
    let ambient = [
        pair("PATH", "/usr/bin"),
        pair("REX_SESSION", "session:ambient"),
        pair("REX_APP", "rex"),
        pair("REX_CUSTOM", "leak"),
    ];
    assert_eq!(
        filter_launch_allowlist(ambient.clone()),
        vec![pair("PATH", "/usr/bin")]
    );
    let environment = spec.launch_environment(&configured, &ambient).unwrap();
    assert!(
        environment
            .iter()
            .all(|(name, _)| !name.starts_with("REX_")),
        "REX_* variables must never enter launch environment: {environment:?}"
    );
    assert!(environment.contains(&pair("PATH", "/usr/bin")));
    assert!(environment.contains(&pair("XDG_CONFIG_HOME", "/home/user/.config")));
}
