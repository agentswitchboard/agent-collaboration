//! The product against real programs that somebody opened for it in a private Rex server.
use crate::{live_rex::Router, worker::direct};
use router_clock::{RuntimeClock, SystemRuntimeClock};
use std::{fmt::Write as _, sync::Arc, time::Duration};
use switchboard_rex_delivery::{domain::RexInteractiveHarness as Harness, test_support::FakeRex};

/// Lets something wait for the chat in each pane and writes down the screen before and after with
/// the outcome. The caller prepares the panes and judges the record.
///
/// `REX_TEST_SERVER` is the address of a private server, `REX_TEST_PANES` a list such as
/// `claude=block:…,codex=block:…`, and `REX_TEST_RECORD` the file to write. With
/// `REX_TEST_RENAME`, such as `/x/agy=/x/agy.123.old`, the first program's file is renamed after its
/// message, and a second message follows.
#[tokio::test]
#[ignore = "needs a private Rex server with open programs; see the comment"]
async fn tell_the_chats_in_prepared_panes() {
    let given = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is missing"));
    let server = given("REX_TEST_SERVER");
    assert!(
        server.starts_with("unix:///") && !server.ends_with("/rex/server.sock"),
        "never the server of the person who runs this"
    );
    let clock = Arc::new(SystemRuntimeClock::new());
    let program = std::env::home_dir()
        .unwrap()
        .join(crate::live_rex::INSTALLED);
    let router = Router::around(program.clone(), clock.clone(), Arc::new(FakeRex::default()));
    let mut record = String::new();
    for (chat, pane) in (1_u16..).zip(given("REX_TEST_PANES").split(',')) {
        let (name, block) = pane.split_once('=').unwrap();
        let ask = async |method: &str, payload: &str| -> serde_json::Value {
            let output = tokio::process::Command::new(&program)
                .args([
                    "--autostart=false",
                    "-S",
                    &server,
                    "block",
                    "call",
                    "-b",
                    block,
                ])
                .args([method, payload])
                .env_clear()
                .output()
                .await
                .unwrap();
            serde_json::from_slice(&output.stdout).unwrap()
        };
        let screen = async || {
            let area =
                r#"{"format":"text","trim":true,"area":{"from":{"tag":"active","x":0,"y":0}}}"#;
            ask("format", area).await["content"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let process = ask("process", "{}").await;
        let pid = i32::try_from(process["foreground"]["pid"].as_i64().unwrap()).unwrap();
        let harness = Harness::parse(name).unwrap();
        let before = screen().await;
        let bound = router.bind_at(&server, chat, harness, block, pid).await;
        let outcome = match bound {
            Ok(()) => {
                let outcome = router.tell_with(&clock, chat, direct(chat)).await;
                outcome.to_string()
            }
            Err(reason) => format!("not bound: {reason}"),
        };
        // Only time can show that nothing more comes. The program is not ours, so it cannot tell.
        clock.sleep_for(Duration::from_millis(1500)).await;
        let after = screen().await;
        let changed = if before == after {
            "unchanged"
        } else {
            "changed"
        };
        write!(
            record,
            "# {name} ({})\n\noutcome: {outcome}\nscreen: {changed}\n\n## before\n```\n{before}\n```\n\n## after\n```\n{after}\n```\n\n",
            process["foreground"]["name"]
        )
        .unwrap();
        if let Ok(rename) = std::env::var("REX_TEST_RENAME") {
            let (from, to) = rename.split_once('=').unwrap();
            std::fs::rename(from, to).unwrap();
            let renamed = std::path::Path::new(to).file_name().unwrap().to_str();
            let mut process = ask("process", "{}").await;
            while process["foreground"]["name"].as_str() != renamed {
                clock.sleep_for(Duration::from_millis(50)).await;
                process = ask("process", "{}").await;
            }
            let outcome = router.tell_with(&clock, chat, direct(100 + chat)).await;
            clock.sleep_for(Duration::from_millis(1500)).await;
            write!(
                record,
                "# {name}, renamed while it runs: Rex calls it {}, process {}\n\noutcome: {outcome}\n\n```\n{}\n```\n",
                process["foreground"]["name"],
                process["foreground"]["pid"],
                screen().await
            )
            .unwrap();
        }
    }
    std::fs::write(given("REX_TEST_RECORD"), record).unwrap();
}
