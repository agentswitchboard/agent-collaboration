//! The setup ends, or is refused a write, between any two of its steps, and the person writes
//! in between. Nothing of theirs is lost, and one more undo leaves nothing of ours.
use super::{
    tests::{FILES, Home, block_on, router},
    *,
};
use crate::stop_point::{Stop, stopped_at};
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reach_test_support::ReachTracker;
use serde_json::json;
use std::cell::RefCell;

/// What a person can have in each file, or put there later.
const THEIRS: [&[Option<&str>]; 6] = [
    &[
        None,
        Some(r#"{"mcpServers": {}, "projects": {"/x": {}}}"#),
        Some(r#"{"mcpServers": {"agent-router-session": {"command": "mine"}}}"#),
        Some(
            r#"{"mcpServers": {"agent-router-session": {"httpUrl": "http://127.0.0.1:5/mcp/session", "headers": {"X": "1"}}}}"#,
        ),
    ],
    &[
        None,
        Some("{}"),
        Some("{ /* none */ \"permissions\": {} }\n"),
        Some(
            "{\n  \"permissions\": {\n    \"allow\": [],\n    \"deny\": [\"Read(.env)\"]\n  }\n}\n",
        ),
        Some("{\"permissions\":{\"allow\":[\"Read\"]}}"),
    ],
    &[
        None,
        Some(""),
        Some("# mine\nmodel = \"x\"\n"),
        Some("[mcp_servers.agent-router-workspace]\ncommand = \"mine\"\n"),
        Some("[mcp_servers.agent-router-session]\nurl = 'http://127.0.0.1:9/mcp/session' # old\n"),
    ],
    &[None, Some("# the person's own rules\n"), Some("")],
    &[
        None,
        Some("{\"mcpServers\":{ }}"),
        Some("{\n  // mine\n  \"mcpServers\": {\n    \"notes\": {\"command\": \"n\"}\n  }\n}"),
        Some(
            r#"{"mcpServers": {"agent-router-session": {"serverUrl": "https://example.com/mcp"}}}"#,
        ),
        Some(r#"{"mcpServers":{"agent-router-session":{"serverUrl":"http://localhost:7/mcp"}}}"#),
    ],
    &[
        None,
        Some("{}"),
        Some(" \n"),
        Some("{\"permissions\":{\"allow\":[],\"ask\":[\"mcp(*)\"]}}"),
    ],
];

/// Claude writes its file in its own form, and leaves the object of the servers there.
fn claude_value(text: Option<&str>) -> Value {
    let mut value = text.map_or(json!({}), |text| serde_json::from_str(text).unwrap());
    if value.get("mcpServers") == Some(&json!({})) {
        value.as_object_mut().unwrap().remove("mcpServers");
    }
    value
}

fn put(home: &Home, file: &str, text: Option<&str>) {
    match text {
        Some(text) => home.write(file, text),
        None => {
            let _ = std::fs::remove_file(home.path(file));
        }
    }
}

fn pick<'a>(case: &TestCase, texts: &[Option<&'a str>]) -> Option<&'a str> {
    let at = case.draw(gs::integers::<usize>().max_value(texts.len() - 1));
    texts.get(at).copied().flatten()
}

fn history(case: &TestCase, reach: &mut ReachTracker) {
    let home = Home::with(&[]);
    let mut theirs: Vec<Option<&str>> = Vec::new();
    for (file, texts) in FILES.into_iter().zip(THEIRS) {
        let text = pick(case, texts);
        put(&home, file, text);
        theirs.push(text);
    }
    for _ in 0..case.draw(gs::integers::<usize>().min_value(1).max_value(6)) {
        let action = case.draw(gs::integers::<usize>().max_value(4));
        if action == 0 {
            let at = case.draw(gs::integers::<usize>().max_value(FILES.len() - 1));
            let (Some(file), Some(texts), Some(kept)) =
                (FILES.get(at), THEIRS.get(at), theirs.get_mut(at))
            else {
                panic!("one of the six files");
            };
            *kept = pick(case, texts);
            put(&home, file, *kept);
            reach.mark("the person wrote");
            continue;
        }
        let steps = case.draw(gs::integers::<usize>().max_value(160));
        let stop = if case.draw(gs::booleans()) {
            Stop::Killed
        } else {
            Stop::Refused
        };
        let port = 28_000 + case.draw(gs::integers::<u16>().max_value(1));
        let (done, was_reached) = stopped_at(steps, stop, || {
            if action == 1 {
                block_on(home.setup().undo()).map(drop)
            } else {
                let reason = SetupReason::PersonAsks;
                block_on(home.setup().apply(&router(port), reason)).map(drop)
            }
        });
        reach.mark(match (action, was_reached, stop) {
            (_, false, _) => "it ran to its end",
            (1, true, Stop::Killed) => "an undo was killed",
            (1, true, Stop::Refused) => "an undo was refused a write",
            (_, true, Stop::Killed) => "an apply was killed",
            (_, true, Stop::Refused) => "an apply was refused a write",
        });
        assert_eq!(done.is_none(), was_reached && stop == Stop::Killed);
    }

    // The first may still tell that a file of ours is the person's by now.
    block_on(home.setup().undo()).unwrap();
    assert_eq!(block_on(home.setup().undo()).unwrap(), []);
    for (at, (file, theirs)) in FILES.into_iter().zip(theirs).enumerate() {
        let left = home.text(file);
        if at == 0 {
            assert_eq!(
                claude_value(left.as_deref()),
                claude_value(theirs),
                "{file}"
            );
        } else {
            assert_eq!(left.as_deref(), theirs, "{file}");
        }
    }
    let record = std::fs::read_to_string(home.setup().root.join("harness-setup.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&record).unwrap(),
        json!({"version": 1, "enabled": false, "files": {}})
    );
}

#[test]
fn whatever_ends_it_and_whoever_writes_nothing_of_theirs_is_lost_and_nothing_of_ours_stays() {
    let reach = RefCell::new(ReachTracker::new(&[
        "the person wrote",
        "it ran to its end",
        "an undo was killed",
        "an undo was refused a write",
        "an apply was killed",
        "an apply was refused a write",
    ]));
    Hegel::new(|case| history(&case, &mut reach.borrow_mut()))
        .settings(Settings::new().test_cases(150))
        .run();
    reach.into_inner().assert_all_reached();
}

/// The new entry of an earlier server is on its way at each of these steps. The next start
/// has it, with the person's own field, whatever ended the one before.
#[test]
fn a_claude_server_that_was_taken_out_is_back_after_the_next_start() {
    for stop in [Stop::Killed, Stop::Refused] {
        for steps in 0..200 {
            let home = Home::with(&[(FILES[0], THEIRS[0][3].unwrap())]);
            for unused in [".codex", ".gemini"] {
                std::fs::remove_dir_all(home.path(unused)).unwrap();
            }
            let (_, was_reached) = stopped_at(steps, stop, || {
                block_on(
                    home.setup()
                        .apply(&router(28_000), SetupReason::RouterStarts),
                )
            });
            assert_eq!(block_on(home.apply(28_001)), [], "{stop:?} after {steps}");
            let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
            assert_eq!(
                claude["mcpServers"]["agent-router-session"],
                json!({"httpUrl": "http://127.0.0.1:28001/mcp/session", "headers": {"X": "1"}}),
                "{stop:?} after {steps}"
            );
            if !was_reached {
                assert!(steps > 40, "every step was tried");
                break;
            }
        }
    }
}

/// The person puts another server there after the setup has looked.
#[test]
fn a_server_that_changes_after_the_look_is_left_and_named() {
    struct Changing {
        path: PathBuf,
        inner: Arc<dyn ClaudeServers>,
    }
    impl ClaudeServers for Changing {
        fn add<'a>(
            &'a self,
            name: &'a str,
            server: &'a Value,
        ) -> futures_util::future::BoxFuture<'a, Result<(), String>> {
            // While the first one is added, the person writes theirs under the next name.
            let added = self.inner.add(name, server);
            Box::pin(async move {
                added.await?;
                if name == "agent-router-session" {
                    let mut value: Value =
                        serde_json::from_str(&std::fs::read_to_string(&self.path).unwrap())
                            .unwrap();
                    value["mcpServers"]["agent-router-coordination"] = json!({"command": "mine"});
                    std::fs::write(&self.path, value.to_string()).unwrap();
                }
                Ok(())
            })
        }
        fn remove<'a>(
            &'a self,
            name: &'a str,
        ) -> futures_util::future::BoxFuture<'a, Result<(), String>> {
            self.inner.remove(name)
        }
    }
    let earlier = r#"{"mcpServers": {"agent-router-coordination": {"url": "http://127.0.0.1:5/mcp/coordination"}}}"#;
    let home = Home::with(&[(FILES[0], earlier)]);
    let mut setup = home.setup();
    setup.claude = Arc::new(Changing {
        path: home.path(FILES[0]),
        inner: setup.claude,
    });
    let done = block_on(setup.apply(&router(28_000), SetupReason::RouterStarts)).unwrap();
    let SetupOutcome::Done(problems) = done else {
        panic!("it is on");
    };
    assert!(
        problems[0].reason.contains("was changed meanwhile"),
        "{problems:?}"
    );
    let claude: Value = serde_json::from_str(&home.text(FILES[0]).unwrap()).unwrap();
    assert_eq!(
        claude["mcpServers"]["agent-router-coordination"],
        json!({"command": "mine"})
    );
}
