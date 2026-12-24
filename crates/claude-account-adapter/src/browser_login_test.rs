use super::*;
use crate::test_fixtures::{manual_clock, personal, private_root};
use std::{fs, os::unix::fs::PermissionsExt};

#[tokio::test]
async fn login_keeps_the_isolated_child_until_the_matching_code() {
    let (_tmp, root, default) = private_root();
    let homes = crate::ClaudeHomeManager::for_router_root(&root, default).unwrap();
    let profile = personal(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let executable = root.join("fixture");
    let expected = home.config_dir.clone();
    fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
[ "$CLAUDE_CONFIG_DIR" = '{}' ] || exit 2
if [ "$*" = "auth logout" ] && [ "$#" = 2 ]; then
    [ -d "$CLAUDE_CONFIG_DIR" ] || exit 2
    [ ! -e "$CLAUDE_CONFIG_DIR/refuse" ] || exit 1
    touch "$CLAUDE_CONFIG_DIR/logged-out"
    exit 0
fi
[ "$BROWSER" = "/usr/bin/true" ] || exit 2
[ "$#" = 3 ] && [ "$*" = "auth login --claudeai" ] || exit 2
echo 'https://example.invalid/help'
printf '%s' 'https://claude.ai/oauth/authorize?state=' >&2
printf '%s\n' 'matching' >&2
read -r code
if [ "$code" = hang ]; then kill -STOP "$$"; fi
[ "$code" = matching ] || exit 1
"#,
            expected.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let clock = manual_clock();
    let cli = NativeClaudeCli::new(
        executable,
        clock.clone(),
        Duration::from_secs(1),
        vec![("PATH".into(), "/usr/bin:/bin".into())],
    );
    let session = cli.browser_login(&home).await.unwrap();
    assert_eq!(
        session.authorization_uri,
        "https://claude.ai/oauth/authorize?state=matching"
    );
    session
        .finish("matching", Duration::from_secs(60))
        .await
        .unwrap();
    let session = cli.browser_login(&home).await.unwrap();
    assert!(
        session
            .finish("wrong", Duration::from_secs(60))
            .await
            .is_err()
    );
    let session = cli.browser_login(&home).await.unwrap();
    let pid = session.group.unwrap();
    let mut finish = std::pin::pin!(session.finish("hang", Duration::from_secs(2)));
    let deadline =
        router_clock::RuntimeClock::monotonic_now(clock.as_ref()) + Duration::from_secs(2);
    tokio::select! {
        result=&mut finish=>panic!("child did not wait: {result:?}"),
        ()=clock.not_due_check_now(deadline)=>{}
    }
    clock.advance(Duration::from_secs(2)).unwrap();
    assert!(matches!(finish.await, Err(Error::CliTimedOut)));
    assert_eq!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    );
    let session = cli.browser_login(&home).await.unwrap();
    let pid = session.group.unwrap();
    session.cancel().await.unwrap();
    assert_eq!(
        rustix::process::test_kill_process(pid),
        Err(rustix::io::Errno::SRCH)
    );
    fs::write(expected.join("refuse"), "").unwrap();
    assert!(cli.logout(&home).await.is_err());
    assert!(expected.is_dir());
    fs::remove_file(expected.join("refuse")).unwrap();
    cli.logout(&home).await.unwrap();
    assert!(expected.join("logged-out").exists());
}

#[test]
fn a_partial_address_and_lookalike_routes_do_not_complete_the_challenge() {
    let mut stream = switchboard_account_contracts::BrowserLoginOutput::default();
    assert!(stream.push(b"https://claude.ai/oauth/authorize-more?state=help https://claude.ai.example/oauth/authorize ",SIGN_IN_ENDPOINT).is_none());
    assert!(
        stream
            .push(
                b"https://claude.ai/oauth/authorize?state=fi",
                SIGN_IN_ENDPOINT
            )
            .is_none()
    );
    assert!(stream.push(b"xture", SIGN_IN_ENDPOINT).is_none());
    assert_eq!(
        stream.push(b"\n", SIGN_IN_ENDPOINT).as_deref(),
        Some("https://claude.ai/oauth/authorize?state=fixture")
    );
}
