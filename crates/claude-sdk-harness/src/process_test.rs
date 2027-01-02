use super::*;

#[tokio::test]
async fn stderr_bounds_a_whole_line_then_reports_the_next_line_and_eof_tail() {
    let input = format!(
        "{}\nsecond\r\nAuthorization: Bearer canary\nlast",
        "x".repeat(32768)
    );
    let mut lines = vec![];
    read_stderr(input.as_bytes(), |line| lines.push(line)).await;
    assert_eq!(
        lines,
        [
            "x".repeat(2048),
            "second".into(),
            "[sensitive diagnostic withheld]".into(),
            "last".into(),
        ]
    );
}

#[test]
fn bridge_failure_keeps_a_bounded_single_line_reason() {
    let frame = serde_json::json!({
        "code":"session_not_found",
        "message":"  No conversation found\nfor\u{0000} this session   ",
    });
    let failure: crate::protocol::Failure = serde_json::from_value(frame).unwrap();
    let Error::SessionNotFound(reason) = failure.into_error() else {
        panic!("missing transcript was not classified")
    };
    assert_eq!(reason, "No conversation found for this session");
    assert_eq!(sanitized_detail(&"€".repeat(1024), 512).len(), 510);
}

const CHILD_ENV: &str = "CLAUDE_SDK_REX_STRIP_CHILD";
const SENTINEL: &str = "REX_STRIP_CLAUDE_SDK_VERIFIED";

fn child_selector(test_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{relative}::{test_name}")
}

fn parse_env_output(raw: &[u8]) -> std::collections::BTreeMap<String, String> {
    String::from_utf8_lossy(raw)
        .lines()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
        })
        .collect()
}

#[test]
fn bridge_command_builder_strips_inherited_and_explicit_rex_vars() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(child_selector("rex_strip_bridge_child_entrypoint"))
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .env("REX_BLOCK", "block:019f0000-0000-7000-8000-000000000001")
        .env("REX_SERVER", "unix:///tmp/rex.sock")
        .env("REX_SESSION", "session:parent")
        .env("REX_APP", "rex")
        .env("REX_CUSTOM_LEAK", "custom")
        .env("KEEP_NON_REX_MARKER", "ok")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.contains("test result: ok. 1 passed;"),
        "child selector must execute exactly one test:\n{stdout}"
    );
    assert!(
        stdout.contains(SENTINEL),
        "child entrypoint did not emit verification sentinel:\n{stdout}"
    );
}

#[tokio::test]
async fn rex_strip_bridge_child_entrypoint() {
    use std::os::unix::fs::PermissionsExt as _;

    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    for key in [
        "REX_BLOCK",
        "REX_SERVER",
        "REX_SESSION",
        "REX_APP",
        "REX_CUSTOM_LEAK",
    ] {
        assert!(
            std::env::var_os(key).is_some(),
            "parent harness must inherit {key}"
        );
    }
    assert_eq!(std::env::var("KEEP_NON_REX_MARKER").as_deref(), Ok("ok"));

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir =
        TempDir(std::env::temp_dir().join(format!("claude-sdk-rex-strip-{}", Uuid::now_v7())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let dump_env = dir.0.join("dump-env.sh");
    std::fs::write(&dump_env, "#!/bin/sh\nexec /usr/bin/env\n").unwrap();
    std::fs::set_permissions(&dump_env, std::fs::Permissions::from_mode(0o700)).unwrap();
    let sdk_path = dir.0.join("sdk.mjs");
    let url = Url::from_file_path(&sdk_path).unwrap();

    for clear_environment in [false, true] {
        let launch = Launch {
            node: dump_env.clone(),
            sdk: sdk_path.clone(),
            clear_environment,
            environment: std::collections::BTreeMap::from([
                ("REX_EXPLICIT".to_owned(), "leak".to_owned()),
                ("EXPLICIT_KEEP".to_owned(), "yes".to_owned()),
            ]),
        };
        let output = build_command(&launch, &url).output().await.unwrap();
        assert!(output.status.success());
        let env = parse_env_output(&output.stdout);
        let leaked: Vec<_> = env.keys().filter(|k| k.starts_with("REX_")).collect();
        assert!(
            leaked.is_empty(),
            "clear_environment={clear_environment} leaked REX_* env vars: {leaked:?}"
        );
        assert_eq!(
            env.get("EXPLICIT_KEEP").map(String::as_str),
            Some("yes"),
            "clear_environment={clear_environment} must keep explicit non-REX override"
        );
        assert_eq!(
            env.get("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS")
                .map(String::as_str),
            Some("1")
        );
        if clear_environment {
            assert!(!env.contains_key("KEEP_NON_REX_MARKER"));
        } else {
            assert_eq!(
                env.get("KEEP_NON_REX_MARKER").map(String::as_str),
                Some("ok")
            );
        }
    }
    println!("{SENTINEL}");
}
