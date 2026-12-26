use super::*;

#[test]
fn api_key_injection_rejects_blank_and_control_values_and_redacts_debug_output() {
    let mut env = GrokLaunchEnvironment(Zeroizing::new(Vec::new()));
    for key in ["", "  ", "key\n", "bad\0key"] {
        assert_eq!(env.set_personal_key(key), Err(Error::InvalidApiKey));
        assert!(env.entries().is_empty());
    }

    env.set_personal_key("secret-sentinel").unwrap();
    assert_eq!(
        env.entries(),
        &[("XAI_API_KEY".to_owned(), "secret-sentinel".to_owned())]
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
        "GROK_HOME",
        "GROK_AUTH",
        "GROK_AUTH_PATH",
        "GROK_AUTH_PROVIDER_COMMAND",
        "GROK_API_KEY",
        "GROK_CODE_XAI_API_KEY",
        "XAI_API_KEY",
        "XAI_BASE_URL",
        "GROK_DISABLE_API_KEY_AUTH",
        "GROK_XAI_API_BASE_URL",
        "GROK_CLI_CHAT_PROXY_BASE_URL",
        "GROK_MODELS_BASE_URL",
        "GROK_MODELS_LIST_URL",
        "GROK_OAUTH2_ISSUER",
        "CODEX_ROUTER_TOKEN",
    ];
    let ambient = keep
        .iter()
        .cloned()
        .chain(conflicts.map(|name| (name.to_owned(), "conflict".to_owned())))
        .map(|(name, value)| (name.into(), value.into()));

    let env = GrokLaunchEnvironment::from_ambient(ambient).unwrap();

    assert_eq!(env.entries(), keep.as_slice());
    assert!(!format!("{env:?}").contains("keep"));
}
