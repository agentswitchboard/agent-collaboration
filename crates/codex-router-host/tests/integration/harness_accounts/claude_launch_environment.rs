//! A profile's launch specification becomes a cleared, allowlisted child environment.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use acp_client_runtime::{LaunchEnvPolicy, ProviderPersistenceTarget};
use claude_account_adapter::{ClaudeAdapterError, ClaudeLaunchSpec};
use codex_router_host::{ExternalProviderLaunch, apply_claude_launch_spec};
use std::{path::Path, process::Command};

const CHILD_MARKER: &str = "HOST_CLAUDE_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 3] = [
    ("ANTHROPIC_API_KEY", "sk-ant-ambient-canary"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:19999/anthropic"),
    ("ANTHROPIC_AUTH_TOKEN", "router-token-canary"),
];

fn legacy_launch(executable: PathBuf) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: LaunchEnvPolicy::InheritWithOverrides,
        executable,
        arguments: Vec::new(),
        environment: vec![
            (
                "ANTHROPIC_BASE_URL".to_owned(),
                "http://127.0.0.1:18787/anthropic".to_owned(),
            ),
            (
                "ANTHROPIC_AUTH_TOKEN".to_owned(),
                "router-token-canary".to_owned(),
            ),
            (
                "CLAUDE_CONFIG_DIR".to_owned(),
                "/home/user/.claude".to_owned(),
            ),
            (
                "CLAUDE_CODE_EXECUTABLE".to_owned(),
                "/opt/claude/bin/claude".to_owned(),
            ),
        ],
        persistence_target: ProviderPersistenceTarget::Disclosed(
            "May add a Claude Code permission rule to its local settings, or apply only to this Session; Claude chooses and does not report which.",
        ),
    }
}

async fn personal_spec(f: &Fixture) -> ClaudeLaunchSpec {
    let runtime = f.runtime(Arc::new(Events::default())).await;
    runtime
        .controller()
        .store()
        .save_profile(&f.profile(3))
        .await
        .unwrap();
    let session = f.record("launch", None).await;
    let sessions = [session.clone()];
    runtime
        .select_and_pin_claude_session(&f.request(&sessions), &session, None)
        .await
        .unwrap()
        .1
}

#[tokio::test]
async fn applying_a_spec_clears_the_proxy_pair_and_pins_the_isolated_directory() {
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let spec = personal_spec(&f).await;
    let mut launch = legacy_launch(PathBuf::from("node"));
    apply_claude_launch_spec(&mut launch, &spec).unwrap();
    assert_eq!(launch.env_policy, LaunchEnvPolicy::ClearAndAllowlist);
    assert!(
        launch.arguments.is_empty(),
        "SDK startup must not pass command-line arguments"
    );
    let value = |name: &str| {
        launch
            .environment
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(
        value("CLAUDE_CONFIG_DIR"),
        spec.config_dir.to_str().map(str::to_owned)
    );
    assert_eq!(
        value("CLAUDE_CODE_EXECUTABLE").as_deref(),
        Some("/opt/claude/bin/claude")
    );
    assert!(
        launch
            .environment
            .iter()
            .all(|(name, value)| !name.starts_with("ANTHROPIC_") && !value.contains("canary"))
    );
    let mut bare = legacy_launch(PathBuf::from("node"));
    bare.arguments = vec!["--bare".to_owned()];
    let before = bare.clone();
    assert!(matches!(
        apply_claude_launch_spec(&mut bare, &spec),
        Err(ClaudeAdapterError::BareFlagForbidden)
    ));
    assert_eq!(bare, before, "a refused launch is left untouched");
}

/// Spawn exactly as the SDK transport does for each policy.
fn spawn_like_transport(launch: &ExternalProviderLaunch) {
    let mut command = Command::new(&launch.executable);
    match launch.env_policy {
        LaunchEnvPolicy::ClearAndAllowlist => {
            command.env_clear();
        }
        LaunchEnvPolicy::InheritWithOverrides => {}
    }
    let status = command
        .args(&launch.arguments)
        .envs(launch.environment.iter().map(|(k, v)| (k, v)))
        .status()
        .unwrap();
    assert!(status.success());
}

fn recorded(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .collect()
}

#[test]
fn ambient_anthropic_variables_never_reach_an_applied_claude_child() {
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("{module}::ambient_launch_child"),
            "--nocapture",
        ])
        .env(CHILD_MARKER, "1")
        .envs(CANARIES)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    crate::assert_one_child_test_passed(&output.stdout);
    assert!(String::from_utf8_lossy(&output.stdout).contains("HOST-CLAUDE-AMBIENT-CHILD-OK"));
}

#[tokio::test]
async fn ambient_launch_child() {
    if std::env::var_os(CHILD_MARKER).is_none() {
        return;
    }
    for (name, value) in CANARIES {
        assert_eq!(
            std::env::var(name).unwrap(),
            value,
            "the child must hold {name}"
        );
    }
    let mut f = Fixture::new().await;
    f.scope.harness = AccountHarnessKind::Claude;
    let spec = personal_spec(&f).await;
    let record = f.root.join("child-env");
    let recorder = f.root.join("recorder");
    std::fs::write(
        &recorder,
        format!("#!/bin/sh\n/usr/bin/env > '{}'\n", record.display()),
    )
    .unwrap();
    std::fs::set_permissions(&recorder, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The unapplied legacy policy inherits the ambient canaries: the control is not vacuous.
    let legacy = legacy_launch(recorder.clone());
    spawn_like_transport(&legacy);
    assert!(recorded(&record).contains(&(
        "ANTHROPIC_API_KEY".to_owned(),
        "sk-ant-ambient-canary".to_owned()
    )));
    let mut applied = legacy_launch(recorder);
    apply_claude_launch_spec(&mut applied, &spec).unwrap();
    spawn_like_transport(&applied);
    let child = recorded(&record);
    for (name, value) in &child {
        assert!(!name.starts_with("ANTHROPIC_"), "{name} reached the child");
        assert!(!value.contains("canary"), "{name} carries a canary");
    }
    assert!(child.contains(&(
        "CLAUDE_CONFIG_DIR".to_owned(),
        spec.config_dir.to_string_lossy().into_owned()
    )));
    println!("HOST-CLAUDE-AMBIENT-CHILD-OK");
}
