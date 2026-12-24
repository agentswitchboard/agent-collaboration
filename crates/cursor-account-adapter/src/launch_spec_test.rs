use super::*;

#[test]
fn api_key_injection_rejects_blank_and_control_values_and_redacts_debug_output() {
    let mut env = CursorLaunchEnvironment(Zeroizing::new(Vec::new()));
    for key in ["", "  ", "key\n", "bad\0key"] {
        assert_eq!(env.set_personal_key(key), Err(Error::InvalidApiKey));
        assert!(env.entries().is_empty());
    }

    env.set_personal_key("secret-sentinel").unwrap();
    assert_eq!(
        env.entries(),
        &[("CURSOR_API_KEY".to_owned(), "secret-sentinel".to_owned())]
    );
    assert!(!format!("{env:?}").contains("secret-sentinel"));
}

#[test]
fn ambient_environment_retains_shell_and_toolchain_settings_but_drops_profile_conflicts() {
    let keep = [
        "HOME",
        "PATH",
        "LANG",
        "LC_ALL",
        "SSH_AUTH_SOCK",
        "MISE_DATA_DIR",
        "GH_HOST",
        "HTTPS_PROXY",
        "UNRELATED",
    ]
    .map(|name| (name.to_owned(), "keep".to_owned()));
    let conflicts = [
        "CURSOR_API_KEY",
        "CURSOR_API_ENDPOINT",
        "CURSOR_API_KEY_FILE",
        "CURSOR_CONFIG",
        "AGENT_CLI_CREDENTIAL_STORE",
        "CODEX_ROUTER_TOKEN",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "NO_OPEN_BROWSER",
    ];
    let ambient = keep
        .iter()
        .cloned()
        .chain(conflicts.map(|name| (name.to_owned(), "conflict".to_owned())))
        .map(|(name, value)| (name.into(), value.into()));

    let env = CursorLaunchEnvironment::from_ambient(ambient).unwrap();

    assert_eq!(env.entries(), keep.as_slice());
    assert!(!format!("{env:?}").contains("keep"));
}
