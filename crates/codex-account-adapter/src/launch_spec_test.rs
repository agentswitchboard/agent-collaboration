use super::*;
use switchboard_account_contracts::AccountProfileId;

#[test]
fn profile_only_launch_does_not_match_when_shared_skills_are_expected() {
    let home = ProfileHomeSpec {
        auth_method: switchboard_account_contracts::HarnessAuthMethod::OAuth,
        profile_id: AccountProfileId::new_v7(1, [2; 10]),
        root_dir: "/state/profile".into(),
        socket_path: "/state/door.sock".into(),
    };
    let expected = [home.skills_root(), PathBuf::from("/user/.agents/skills")];
    let mut spec = build_launch_spec(
        Path::new("codex"),
        &home,
        DoorEpoch::initial(),
        LaunchMode::Create,
        false,
    );
    assert!(!spec.matches_home_spec(&home, &expected));
    spec.read_only_skill_roots = expected.to_vec();
    assert!(spec.matches_home_spec(&home, &expected));
}

#[test]
fn child_environment_replaces_only_conflicts_and_preserves_user_tools() {
    // What would send an account's sessions elsewhere, written out: a name that is taken off
    // the list by mistake fails here.
    let conflicts = [
        "CODEX_ACCESS_TOKEN",
        "CODEX_AGENT_IDENTITY_AUTHAPI_BASE_URL",
        "CODEX_AGENT_IDENTITY_JWKS_BASE_URL",
        "CODEX_API_KEY",
        "CODEX_APP_SERVER_CHATGPT_BASE_URL",
        "CODEX_APP_SERVER_DEV_OPEN_APP_URL",
        "CODEX_APP_SERVER_DISABLE_MANAGED_CONFIG",
        "CODEX_APP_SERVER_LOGIN_CLIENT_ID",
        "CODEX_APP_SERVER_LOGIN_ISSUER",
        "CODEX_APP_SERVER_MANAGED_CONFIG_PATH",
        "CODEX_APP_SERVER_TEST_USER_CONFIG_FILE",
        "CODEX_APP_SERVER_USE_LOCAL_DAEMON",
        "CODEX_AUTHAPI_BASE_URL",
        "CODEX_CONNECTORS_TOKEN",
        "CODEX_DAEMON_SHUTDOWN_SOCKET",
        "CODEX_EXEC_SERVER_NOISE_AUTH_TOKEN",
        "CODEX_EXEC_SERVER_NOISE_CHATGPT_ACCOUNT_ID",
        "CODEX_EXEC_SERVER_NOISE_ENVIRONMENT_ID",
        "CODEX_EXEC_SERVER_NOISE_REGISTRY_URL",
        "CODEX_EXEC_SERVER_URL",
        "CODEX_GUARDIAN_DECISIONS_API_KEY",
        "CODEX_HOME",
        "CODEX_OSS_BASE_URL",
        "CODEX_OSS_PORT",
        "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
        "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
        "CODEX_ROLLOUT_TRACE_ROOT",
        "CODEX_ROUTER_TOKEN",
        "CODEX_SQLITE_HOME",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "OPENAI_FEDERATION_RULE_ID",
        "OPENAI_IDENTITY_TOKEN_FILE",
        "OPENAI_IDENTITY_TOKEN_SOURCE",
        "OPENAI_ORGANIZATION",
        "OPENAI_PROJECT",
        "OPENAI_SPIFFE_AUDIENCE",
        "OPENAI_SPIFFE_ID",
        "OPENAI_WORKLOAD_IDENTITY_CONTEXT",
    ];
    let mut listed = CONFLICTING_ENVIRONMENT;
    listed.sort_unstable();
    assert_eq!(listed, conflicts);
    let owners = [
        "HOME",
        "PATH",
        "LANG",
        "SSH_AUTH_SOCK",
        "GH_TOKEN",
        "HTTPS_PROXY",
        "ANTHROPIC_API_KEY",
        "AWS_PROFILE",
        "MISE_DATA_DIR",
        "PNPM_HOME",
        "CODEX_CA_CERTIFICATE",
        "A_TOOL_NOBODY_KNOWS",
    ];
    let ambient = |name: &&str| (OsString::from(*name), OsString::from("ambient"));
    let given = conflicts.iter().chain(&owners).map(ambient);
    let mut expected: Vec<_> = owners.iter().map(ambient).collect();
    expected.push(("CODEX_HOME".into(), "/isolated".into()));
    assert_eq!(launch_environment(given, Path::new("/isolated")), expected);
}
