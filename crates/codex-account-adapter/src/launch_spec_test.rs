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
    let ambient = [
        "OPENAI_BASE_URL",
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CODEX_AUTHAPI_BASE_URL",
        "CODEX_SQLITE_HOME",
        "CODEX_ROUTER_TOKEN",
        "CODEX_HOME",
        "HOME",
        "PATH",
        "LANG",
        "SSH_AUTH_SOCK",
        "GH_TOKEN",
        "MISE_DATA_DIR",
        "PNPM_HOME",
        "OPENAI_PROJECT",
        "CUSTOM_TOOL",
    ]
    .map(|name| (OsString::from(name), OsString::from("ambient")));
    let mut expected = ambient.iter().skip(8).cloned().collect::<Vec<_>>();
    expected.push(("CODEX_HOME".into(), "/isolated".into()));
    let actual = launch_environment(ambient.into_iter(), Path::new("/isolated"));
    assert_eq!(actual, expected);
}
