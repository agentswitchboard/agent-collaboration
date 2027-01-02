use super::*;
use std::collections::BTreeMap;
use std::path::Path;

const CHILD_ENV: &str = "HOST_REX_STRIP_CHILD";
const SENTINEL: &str = "REX_STRIP_HOST_VERIFIED";

fn child_selector(test_name: &str) -> String {
    let module = module_path!();
    let relative = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{relative}::{test_name}")
}

fn parse_env_output(raw: &str) -> BTreeMap<String, String> {
    raw.lines()
        .filter_map(|line| {
            line.split_once('=')
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn assert_rex_stripped(label: &str, env: &BTreeMap<String, String>) {
    let leaked: Vec<_> = env.keys().filter(|k| k.starts_with("REX_")).collect();
    assert!(
        leaked.is_empty(),
        "{label} leaked REX_* env vars: {leaked:?}"
    );
    assert_eq!(
        env.get("EXPLICIT_KEEP").map(String::as_str),
        Some("yes"),
        "{label} must keep explicit non-REX override"
    );
    assert_eq!(
        env.get("KEEP_NON_REX_MARKER").map(String::as_str),
        Some("ok"),
        "{label} must preserve inherited non-REX env vars"
    );
}

#[test]
fn process_group_child_and_command_spec_strip_rex_vars() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(child_selector("rex_strip_host_child_entrypoint"))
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
async fn rex_strip_host_child_entrypoint() {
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

    let spec = ChildCommandSpec::new(PathBuf::from("/usr/bin/env"))
        .with_environment("REX_EXPLICIT", "leak")
        .with_environment("EXPLICIT_KEEP", "yes");

    // 1. ChildCommandSpec::command_for_executable
    let tokio_out = spec
        .command_for_executable(Path::new("/usr/bin/env"))
        .output()
        .await
        .unwrap();
    assert!(tokio_out.status.success());
    assert_rex_stripped(
        "ChildCommandSpec::command_for_executable",
        &parse_env_output(&String::from_utf8_lossy(&tokio_out.stdout)),
    );

    // 2. ChildCommandSpec::std_command
    let std_out = spec.std_command().output().unwrap();
    assert!(std_out.status.success());
    assert_rex_stripped(
        "ChildCommandSpec::std_command",
        &parse_env_output(&String::from_utf8_lossy(&std_out.stdout)),
    );

    // 3. ProcessGroupChild::spawn (even on a direct tokio Command with explicit REX_*)
    let dir = tempfile::tempdir().unwrap();
    let out_file = dir.path().join("env.txt");
    let mut direct = Command::new("/bin/sh");
    direct
        .args(["-c", "exec /usr/bin/env > \"$OUT_FILE\""])
        .env("OUT_FILE", &out_file)
        .env("REX_EXPLICIT", "leak")
        .env("EXPLICIT_KEEP", "yes")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = ProcessGroupChild::spawn(&mut direct).unwrap();
    let status = child.wait().await.unwrap();
    assert!(status.success());
    let direct_env = std::fs::read_to_string(&out_file).unwrap();
    assert_rex_stripped("ProcessGroupChild::spawn", &parse_env_output(&direct_env));

    println!("{SENTINEL}");
}
