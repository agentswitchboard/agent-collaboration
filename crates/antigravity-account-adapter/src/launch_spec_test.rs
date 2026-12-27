use super::*;
use crate::test_fixtures::id;

fn home() -> AntigravityProfileHome {
    let home = PathBuf::from("/state/accounts/antigravity/p");
    let app_data_dir = home.join("gemini/app-data");
    AntigravityProfileHome {
        profile_id: id(1),
        skill_roots: vec![
            app_data_dir.join("skills"),
            home.join("gemini/config/skills"),
            home.join("gemini/config/plugins"),
        ],
        gemini_dir: home.join("gemini"),
        app_data_dir,
        home,
    }
}

fn oauth_spec() -> AntigravityLaunchSpec {
    build_launch_spec(
        &home(),
        DoorEpoch::initial().next().unwrap(),
        LaunchMode::Create,
        AntigravityCredentialSource::OAuth,
    )
    .unwrap()
}

fn pair(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

#[test]
fn arguments_name_the_profiles_absolute_gemini_directory() {
    let mut spec = oauth_spec();
    assert_eq!(
        spec.arguments,
        [
            "acp",
            "--gemini-dir",
            "/state/accounts/antigravity/p/gemini",
            "--app-data-dir",
            "app-data",
        ]
    );
    assert!(spec.acp_authenticate_params().is_none());
    assert!(spec.matches_home(&home()));
    spec.arguments
        .extend(["--gemini-dir".to_owned(), "/other".to_owned()]);
    assert!(!spec.matches_home(&home()));
    assert!(spec.launch_environment(&[], &[]).is_err());
}

#[test]
fn both_environment_sources_drop_only_conflicts_and_pin_oauth_storage() {
    let conflicts = [
        "GOOGLE_GEMINI_BASE_URL",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "GOOGLE_GENAI_USE_VERTEXAI",
        "GOOGLE_VERTEX_BASE_URL",
        "CODEX_ROUTER_TOKEN",
        "GEMINI_HOME",
    ]
    .map(|name| pair(name, "conflict"));
    let keep = [
        pair("HOME", "/home/user"),
        pair("PATH", "/usr/bin"),
        pair("SSH_AUTH_SOCK", "/tmp/agent.sock"),
        pair("GOOGLE_APPLICATION_CREDENTIALS", "adc"),
        pair("GOOGLE_CLOUD_PROJECT", "project"),
        pair("VERTEX_PROJECT", "vertex"),
        pair("VERTEX_LOCATION", "location"),
        pair("GH_CUSTOM", "gh"),
        pair("MISE_TOOL", "mise"),
        pair("PNPM_HOME", "/tools"),
    ];
    for (configured, ambient) in [
        (conflicts.to_vec(), keep.to_vec()),
        (keep.to_vec(), conflicts.to_vec()),
    ] {
        let mut configured = configured;
        configured.push(pair("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "0"));
        let env = oauth_spec()
            .launch_environment(&configured, &ambient)
            .unwrap();
        assert_eq!(env.len(), keep.len() + 1);
        assert!(env.contains(&pair("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1")));
        assert!(keep.iter().all(|entry| env.contains(entry)));
    }
}

#[test]
fn restore_comparison_rejects_missing_or_foreign_skill_roots() {
    let mut launch = oauth_spec();
    let mut expected = home();
    let shared = PathBuf::from("/home/user/.agents/skills");
    expected.skill_roots.push(shared.clone());
    assert!(!launch.matches_home(&expected));
    launch.read_only_skill_roots.push(shared);
    assert!(launch.matches_home(&expected));
    launch.read_only_skill_roots.push("/sibling/skills".into());
    assert!(!launch.matches_home(&expected));
}

#[test]
fn a_launch_reads_the_settings_that_its_own_profile_has() {
    let folder = tempfile::tempdir().unwrap();
    let mut spec = oauth_spec();
    spec.profile_home = folder.path().to_owned();
    assert_eq!(spec.settings().unwrap(), serde_json::Value::Null);
    let settings = folder.path().join("gemini/app-data/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, r#"{"permissions":{"deny":["mcp(*)"]}}"#).unwrap();
    assert_eq!(
        spec.settings().unwrap(),
        serde_json::json!({"permissions": {"deny": ["mcp(*)"]}})
    );
    std::fs::write(&settings, "{").unwrap();
    assert!(spec.settings().is_err(), "a deny is never read as absent");
}
