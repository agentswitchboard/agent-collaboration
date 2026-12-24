use super::*;
use crate::test_fixtures::{manual_clock, oauth_profile, private_root};
use std::{fs, os::unix::fs::PermissionsExt};

#[tokio::test]
async fn login_keeps_the_isolated_child_until_the_matching_code() {
    let (_tmp, root, default) = private_root();
    let homes = crate::AntigravityHomeManager::for_router_root(&root, default).unwrap();
    let profile = oauth_profile(1, 1);
    let home = homes.prepare_profile_home(&profile).unwrap();
    let executable = root.join("fixture");
    let expected = home.probe_home();
    fs::write(
        &executable,
        format!(
            r#"#!/bin/sh
[ "$HOME" = '{}' ] || exit 2
[ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = 1 ] || exit 2
[ "$BROWSER" = "/usr/bin/true" ] || exit 2
[ "$#" = 2 ] && [ "$*" = "login --no-browser" ] || exit 2
echo 'https://example.invalid/help'
printf '%s' 'https://accounts.google.com/o/oauth2/auth?state=' >&2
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
    let cli = NativeAntigravityCli::new(
        executable,
        clock.clone(),
        Duration::from_secs(1),
        vec![("PATH".into(), "/usr/bin:/bin".into())],
    );
    let session = cli.browser_login(&home).await.unwrap();
    assert_eq!(
        session.authorization_uri,
        "https://accounts.google.com/o/oauth2/auth?state=matching"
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
}
