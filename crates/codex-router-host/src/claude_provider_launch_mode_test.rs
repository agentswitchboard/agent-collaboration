use super::*;
use crate::ExternalProviderLaunchBinding;
use tempfile::tempdir;

fn claude_startup() -> ExternalProviderStartup {
    let mut binding = ExternalProviderLaunchBinding::claude("claude-agent-acp".into(), Vec::new())
        .expect("Claude ACP launch binding");
    binding.launch.environment = vec![("PATH".to_owned(), "/fixture/bin".to_owned())];
    ExternalProviderStartup::Launch(binding)
}

#[tokio::test]
async fn accounts_mode_skips_the_loopback_proxy_even_without_a_router_token() {
    let secrets = tempdir().expect("secret root without a local token");
    for root in [Some(secrets.path()), None] {
        let configured = provider_launches_for_accounts_mode(
            vec![claude_startup()],
            true,
            "127.0.0.1:18787".parse().expect("Router endpoint"),
            root,
        )
        .await
        .expect("accounts mode needs no Router token");
        let ExternalProviderStartup::Launch(claude) = &configured[0] else {
            panic!("Claude stays launchable in accounts mode")
        };
        assert_eq!(
            claude.launch.environment,
            vec![("PATH".to_owned(), "/fixture/bin".to_owned())]
        );
        assert!(
            !claude
                .launch
                .environment
                .iter()
                .any(|(name, _)| name == ANTHROPIC_BASE_URL_ENV || name == ANTHROPIC_AUTH_TOKEN_ENV)
        );
    }
}

#[tokio::test]
async fn default_mode_keeps_the_legacy_proxy_configuration() {
    let secrets = tempdir().expect("secret root without a local token");
    let configured = provider_launches_for_accounts_mode(
        vec![claude_startup()],
        false,
        "127.0.0.1:18787".parse().expect("Router endpoint"),
        Some(secrets.path()),
    )
    .await
    .expect("missing token is an availability result");
    let ExternalProviderStartup::Unavailable { reason, .. } = &configured[0] else {
        panic!("default mode still requires the local Router token")
    };
    assert!(String::from((*reason).clone()).contains("local Router token required"));
}

#[tokio::test]
async fn older_claude_proxy_launch_matches_accounts_off_and_is_removed_from_the_managed_template() {
    let secrets = tempdir().unwrap();
    let store = FileSecretStore::open(secrets.path()).unwrap();
    let key = SecretKey::new(LOCAL_ROUTER_TOKEN_KEY).unwrap();
    store
        .write_secret(&key, &SecretString::new("proxy-canary"))
        .unwrap();
    let endpoint = "127.0.0.1:18787".parse().unwrap();
    let mut configured = provider_launches_for_accounts_mode(
        vec![claude_startup()],
        true,
        endpoint,
        Some(secrets.path()),
    )
    .await
    .unwrap();
    let off = provider_launches_for_accounts_mode(
        vec![claude_startup()],
        false,
        endpoint,
        Some(secrets.path()),
    )
    .await
    .unwrap();
    let ExternalProviderStartup::Launch(managed) = &mut configured[0] else {
        panic!("expected managed launch")
    };
    let ExternalProviderStartup::Launch(single) = &off[0] else {
        panic!("expected single launch")
    };
    let older = take_older_session_launch(&mut managed.launch).unwrap();
    assert!(older.environment == single.launch.environment);
    assert!(
        managed
            .launch
            .environment
            .iter()
            .all(|(key, _)| key != ANTHROPIC_BASE_URL_ENV && key != ANTHROPIC_AUTH_TOKEN_ENV)
    );
}
