//! A managed Claude worker retains the user's environment except conflicting provider settings.
#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use acp_client_runtime::{LaunchEnvPolicy, ProviderPersistenceTarget};
use claude_account_adapter::{ClaudeAdapterError, ClaudeLaunchSpec};
use codex_router_host::{ExternalProviderLaunch, apply_claude_launch_spec};
use std::process::Command;

const CHILD_MARKER: &str = "HOST_CLAUDE_AMBIENT_CHILD";
const CANARIES: [(&str, &str); 12] = [
    ("ANTHROPIC_API_KEY", "sk-ant-ambient-canary"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:19999/anthropic"),
    ("ANTHROPIC_AUTH_TOKEN", "router-token-canary"),
    ("ANTHROPIC_CUSTOM_HEADERS", "ambient-headers"),
    ("CLAUDE_CODE_OAUTH_TOKEN", "ambient-setup-token"),
    ("CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST", "1"),
    ("AWS_BEARER_TOKEN_BEDROCK", "ambient-bearer"),
    ("CLAUDE_CODE_USE_BEDROCK", "1"),
    ("CLAUDE_CODE_USE_VERTEX", "1"),
    ("CLAUDE_CODE_USE_FOUNDRY", "1"),
    ("CODEX_ROUTER_TOKEN", "ambient-router"),
    ("CLAUDE_CONFIG_DIR", "/sibling"),
];
const RETAINED: [(&str, &str); 4] = [
    ("ANTHROPIC_MODEL", "fixture-model"),
    ("SSH_AUTH_SOCK", "/fixture/socket"),
    ("MISE_FIXTURE", "fixture-mise"),
    ("LANG", "C"),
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
        persistence_target: ProviderPersistenceTarget::ClaudeSettingsRule,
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
    let mut launch = legacy_launch(PathBuf::from("claude-agent-acp"));
    apply_claude_launch_spec(&mut launch, &spec).unwrap();
    assert_eq!(launch.env_policy, LaunchEnvPolicy::ClearAndAllowlist);
    assert!(
        launch.arguments.is_empty(),
        "prepare_claude_launch requires empty arguments"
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
    for (name, _) in CANARIES {
        if name != "CLAUDE_CONFIG_DIR" {
            assert!(
                value(name).is_none(),
                "{name} must be absent for stored login"
            );
        }
    }
    assert_eq!(value("HOME"), std::env::var("HOME").ok());
    assert_eq!(
        value("CLAUDE_CODE_SYNC_PLUGIN_INSTALL").as_deref(),
        Some("1")
    );
    let mut bare = legacy_launch(PathBuf::from("claude-agent-acp"));
    bare.arguments = vec!["--bare".to_owned()];
    let before = bare.clone();
    assert!(matches!(
        apply_claude_launch_spec(&mut bare, &spec),
        Err(ClaudeAdapterError::BareFlagForbidden)
    ));
    assert_eq!(bare, before, "a refused launch is left untouched");
}

/// Spawn exactly as the ACP transport does for each policy.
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
        .envs(RETAINED)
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
    let mut names = CANARIES.map(|(name, _)| name).to_vec();
    names.extend(RETAINED.map(|(name, _)| name));
    names.extend([
        "HOME",
        "PATH",
        "CLAUDE_CODE_PLUGIN_SEED_DIR",
        "CLAUDE_CODE_SYNC_PLUGIN_INSTALL",
    ]);
    let script = environment_recorder(&record, &names);
    std::fs::write(&recorder, format!("#!/bin/sh\n{script}")).unwrap();
    std::fs::set_permissions(&recorder, std::fs::Permissions::from_mode(0o700)).unwrap();
    // The unapplied legacy policy inherits the ambient canaries: the control is not vacuous.
    let legacy = legacy_launch(recorder.clone());
    spawn_like_transport(&legacy);
    assert!(recorded_environment(&record).unwrap().contains(&(
        "ANTHROPIC_API_KEY".to_owned(),
        "sk-ant-ambient-canary".to_owned()
    )));
    let mut applied = legacy_launch(recorder);
    apply_claude_launch_spec(&mut applied, &spec).unwrap();
    spawn_like_transport(&applied);
    let child = recorded_environment(&record).unwrap();
    for (name, _) in CANARIES {
        if name != "CLAUDE_CONFIG_DIR" {
            assert!(!child.iter().any(|(key, _)| key == name), "{name} leaked");
        }
    }
    for (name, expected) in RETAINED {
        assert!(
            child.contains(&(name.to_owned(), expected.to_owned())),
            "missing {name}"
        );
    }
    for name in ["HOME", "PATH"] {
        assert!(
            child.contains(&(name.to_owned(), std::env::var(name).unwrap())),
            "missing {name}"
        );
    }
    let seed = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".claude/plugins");
    assert!(child.contains(&(
        "CLAUDE_CODE_PLUGIN_SEED_DIR".to_owned(),
        seed.to_str().unwrap().to_owned()
    )));
    assert!(child.contains(&("CLAUDE_CODE_SYNC_PLUGIN_INSTALL".to_owned(), "1".to_owned())));
    assert!(child.contains(&(
        "CLAUDE_CONFIG_DIR".to_owned(),
        spec.config_dir.to_string_lossy().into_owned()
    )));
    println!("HOST-CLAUDE-AMBIENT-CHILD-OK");
}
