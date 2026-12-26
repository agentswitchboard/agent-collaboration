//! Claude account adapter: its dependency closure, the Host's non-ownership of
//! `CLAUDE_CONFIG_DIR`, and workspace-wide custody feature resolution.
use super::*;
use std::{fs, process::Command};

const ROOT_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"];
const ADAPTER_FORBIDDEN: [&str; 14] = [
    "codex-router-proxy",
    "codex-router-secret-store",
    "codex-router-host",
    "claude-sdk-harness",
    "acp-client-runtime",
    "acp-provider-adapters",
    "codex-account-adapter",
    ACCOUNT_STORE.0,
    ACCOUNT_CONTROLLER.0,
    "fleet-identity-protocol",
    "message-board",
    "ring",
    "sha2",
    "sqlx-core",
];

fn workspace_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn claude_adapter_trees_exclude_the_proxy_host_harness_and_legacy_crypto() {
    let root = workspace_root();
    let package = CLAUDE_ACCOUNT_ADAPTER.0;
    for target in ROOT_TARGETS {
        check_package_tree(&root, package, Some(target)).unwrap();
    }
    for forbidden in ADAPTER_FORBIDDEN.into_iter().chain(["sqlx"]) {
        let tree = format!("{package} v1\t\t\nintermediate v2\t\t\n{forbidden} v3\t\t");
        let error = check_package_tree_output(&tree, &[], package).unwrap_err();
        assert!(error.to_string().contains(forbidden), "{error}");
    }
    for feature in ["keychain-test-guard", "test-support"] {
        let tree = format!(
            "{package} v1\t\t\n{} v1\tdefault,{feature}\t",
            CREDENTIAL_CUSTODY.0
        );
        let error = check_package_tree_output(&tree, &[], package).unwrap_err();
        assert!(error.to_string().contains(feature), "{error}");
    }
    let missing_root = format!("{} v1\t\t", CREDENTIAL_CUSTODY.0);
    assert!(check_package_tree_output(&missing_root, &[], package).is_err());
}

#[test]
fn claude_adapter_edges_point_downward_only() {
    let adapter = CLAUDE_ACCOUNT_ADAPTER.0;
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        for forbidden in [
            "codex-router-host",
            "codex-account-adapter",
            ACCOUNT_STORE.0,
        ] {
            let error = graph(&[(adapter, forbidden, kind)])
                .check_policy()
                .unwrap_err();
            assert_eq!(error.destination_name, forbidden);
        }
        let error = graph(&[(ACCOUNT_CONTROLLER.0, adapter, kind)])
            .check_policy()
            .unwrap_err();
        assert_eq!(error.destination_name, adapter);
        assert!(check_boundaries(&graph(&[(adapter, "codex-router-proxy", kind)])).is_err());
        graph(&[
            (adapter, CREDENTIAL_CUSTODY.0, kind),
            ("codex-router-host", adapter, kind),
            ("codex-router-host", CREDENTIAL_CUSTODY.0, kind),
        ])
        .check_policy()
        .unwrap();
    }
}

/// Words that would mean the Host creates a Claude configuration directory or
/// parses Claude credentials itself.
const HOST_FORBIDDEN_TOKENS: [&str; 6] = [
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ClaudeHomeManager",
    "parse_claude_auth_status_json",
    "\"loggedIn\"",
    "setup-token",
];
const DIRECTORY_CREATION: [&str; 4] = ["DirBuilder", "create_dir", "set_permissions", "mkdir"];

fn host_source_violation(path: &Path, source: &str) -> Option<String> {
    if let Some(token) = HOST_FORBIDDEN_TOKENS.iter().find(|t| source.contains(**t)) {
        return Some(format!("{} contains {token}", path.display()));
    }
    if source.contains("claude_account_adapter")
        && let Some(call) = DIRECTORY_CREATION.iter().find(|c| source.contains(**c))
    {
        return Some(format!(
            "{} wires the Claude adapter and creates directories with {call}",
            path.display()
        ));
    }
    None
}

fn rust_sources(directory: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_the_claude_adapter_creates_claude_configuration_directories() {
    let root = workspace_root();
    let mut host = Vec::new();
    rust_sources(&root.join("crates/codex-router-host/src"), &mut host);
    assert!(host.len() > 100, "the Host source scan must see the Host");
    let mut wiring = 0;
    for path in &host {
        let source = fs::read_to_string(path).unwrap();
        wiring += usize::from(source.contains("claude_account_adapter"));
        if let Some(violation) = host_source_violation(path, &source) {
            panic!("{violation}");
        }
    }
    assert!(wiring >= 2, "the Host must wire the Claude adapter");
    let composition = root.join("crates/codex-router-host/src/harness_accounts_composition.rs");
    let original = fs::read_to_string(&composition).unwrap();
    for mutation in [
        "\nfn mkdir(p: &Path) { std::fs::DirBuilder::new().create(p).unwrap(); }",
        "\nconst DIR: &str = \"CLAUDE_CONFIG_DIR\";",
        "\nfn p(c: ClaudeHomeManager) {}",
    ] {
        let mutated = format!("{original}{mutation}");
        assert!(
            host_source_violation(&composition, &mutated).is_some(),
            "mutation escaped the guard: {mutation}"
        );
    }
    let owner =
        fs::read_to_string(root.join("crates/claude-account-adapter/src/profile_directory.rs"))
            .unwrap();
    super::private_folders::assert_uses_the_shared_private_folders(&owner);
    let launch =
        fs::read_to_string(root.join("crates/claude-account-adapter/src/launch_spec.rs")).unwrap();
    assert!(launch.contains("\"CLAUDE_CONFIG_DIR\""));
}

fn inverted_custody_tree(target: &str) -> String {
    let output = Command::new(env!("CARGO"))
        .current_dir(workspace_root())
        .args([
            "tree",
            "--workspace",
            "--locked",
            "--offline",
            "-e",
            "normal,build",
            "--target",
            target,
            "-i",
            CREDENTIAL_CUSTODY.0,
            "--prefix",
            "none",
            "--format",
            "{p}|{f}|",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// A normal or build edge anywhere in the workspace must not unify a custody test feature.
#[test]
fn no_workspace_member_unifies_custody_test_features() {
    for target in ROOT_TARGETS {
        let tree = inverted_custody_tree(target);
        let custody: Vec<_> = tree
            .lines()
            .filter(|line| line.starts_with(&format!("{} v", CREDENTIAL_CUSTODY.0)))
            .collect();
        assert!(
            !custody.is_empty(),
            "{target}: custody absent from the workspace"
        );
        assert!(
            tree.lines()
                .any(|line| line.starts_with("codex-router-host v")),
            "{target}: the Host must depend on custody: {tree}"
        );
        for line in custody {
            let features = line.split('|').nth(1).unwrap();
            assert!(
                !features
                    .split(',')
                    .any(|f| matches!(f, "test-support" | "keychain-test-guard")),
                "{target}: {line}"
            );
        }
    }
}
