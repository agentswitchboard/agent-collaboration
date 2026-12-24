//! Opt-in smoke scaffold. A new session runs only cat and can never select an inherited pane.
use router_clock::{RuntimeClock, SystemRuntimeClock, timeout};
use std::{path::PathBuf, process::Command, time::Duration};

struct Throwaway {
    binary: PathBuf,
    server: String,
    session: String,
}
impl Drop for Throwaway {
    fn drop(&mut self) {
        let result = Command::new(&self.binary)
            .env_clear()
            .args([
                "--autostart=false",
                "-S",
                &self.server,
                "kill",
                "-s",
                &self.session,
            ])
            .status();
        assert!(
            result.is_ok_and(|status| status.success()),
            "throwaway session cleanup failed"
        );
    }
}
#[tokio::test]
#[ignore = "requires an isolated Rex test server"]
async fn disposable_terminal_session() {
    if std::env::var("REX_LIVE_INTEGRATION").as_deref() != Ok("1") {
        return;
    }
    let server = std::env::var("REX_TEST_SERVER").unwrap();
    assert!(
        server.starts_with("unix:///")
            && std::env::var("REX_SERVER").ok().as_ref() != Some(&server)
    );
    let binary =
        PathBuf::from("/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex");
    let clock = SystemRuntimeClock::default();
    let now = clock.utc_now();
    let label = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::ContextV7::new(),
        now.timestamp().try_into().unwrap(),
        now.timestamp_subsec_nanos(),
    ))
    .to_string();
    let new = timeout(
        &clock,
        Duration::from_secs(3),
        tokio::process::Command::new(&binary)
            .env_clear()
            .args([
                "--autostart=false",
                "-S",
                &server,
                "new",
                &label,
                "--shell=none",
                "--",
                "/bin/cat",
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(new.status.success());
    let session = String::from_utf8(new.stdout).unwrap().trim().to_owned();
    assert!(
        session
            .strip_prefix("session:")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    );
    let owned = Throwaway {
        binary,
        server,
        session,
    };
    let view = timeout(
        &clock,
        Duration::from_secs(3),
        tokio::process::Command::new(&owned.binary)
            .env_clear()
            .args([
                "--autostart=false",
                "-S",
                &owned.server,
                "session",
                "inspect",
                &owned.session,
                "--json",
            ])
            .kill_on_drop(true)
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(view.status.success());
    let result: serde_json::Value = serde_json::from_slice(&view.stdout).unwrap();
    assert_eq!(result["session_id"], owned.session);
}
