//! Antigravity account adapter: its chrono-free dependency closure, the Host's
//! non-ownership of managed Antigravity homes, and the adapter's own home ownership.
use super::*;
use std::fs;

const ROOT_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"];
const ADAPTER_FORBIDDEN: [&str; 17] = [
    "codex-router-antigravity-pool",
    "codex-router-proxy",
    "codex-router-secret-store",
    "codex-router-state",
    "codex-router-host",
    "acp-client-runtime",
    "acp-provider-adapters",
    "codex-account-adapter",
    "claude-account-adapter",
    ACCOUNT_STORE.0,
    ACCOUNT_CONTROLLER.0,
    "fleet-identity-protocol",
    "message-board",
    "chrono",
    "ring",
    "sha2",
    "sqlx-core",
];

fn workspace_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn antigravity_adapter_trees_exclude_chrono_legacy_crates_and_test_features() {
    let root = workspace_root();
    let package = ANTIGRAVITY_ACCOUNT_ADAPTER.0;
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

/// The manifest's normal dependencies name neither chrono nor the chrono-backed clock.
#[test]
fn antigravity_adapter_manifest_has_no_direct_chrono_or_router_clock_edge() {
    let manifest =
        fs::read_to_string(workspace_root().join("crates/antigravity-account-adapter/Cargo.toml"))
            .unwrap();
    let normal = manifest
        .split("[dependencies]")
        .nth(1)
        .and_then(|rest| rest.split("\n[").next())
        .unwrap();
    assert!(
        normal.contains("switchboard-credential-custody"),
        "{normal}"
    );
    for forbidden in ["chrono", "router-clock", "codex-router-", "acp-"] {
        assert!(
            !normal
                .lines()
                .any(|line| line.trim_start().starts_with(forbidden)),
            "normal dependency on {forbidden}"
        );
    }
}

#[test]
fn antigravity_adapter_edges_point_downward_only() {
    let adapter = ANTIGRAVITY_ACCOUNT_ADAPTER.0;
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        // The legacy pool and the chrono-backed clock have no layer entry; the real tree
        // and manifest cases above exclude them.
        for forbidden in [
            "codex-router-host",
            "codex-account-adapter",
            "claude-account-adapter",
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

/// Words that would mean the Host creates or locates a managed Antigravity home,
/// sets the CLI's token-storage switch or parses `agy` output itself.
const HOST_FORBIDDEN_TOKENS: [&str; 6] = [
    "AntigravityHomeManager",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "parse_agy_",
    "map_agy_",
    "agy login",
    "accounts/antigravity",
];
const DIRECTORY_CREATION: [&str; 4] = ["DirBuilder", "create_dir", "set_permissions", "mkdir"];

fn host_source_violation(path: &Path, source: &str) -> Option<String> {
    if let Some(token) = HOST_FORBIDDEN_TOKENS.iter().find(|t| source.contains(**t)) {
        return Some(format!("{} contains {token}", path.display()));
    }
    if source.contains("antigravity_account_adapter")
        && let Some(call) = DIRECTORY_CREATION.iter().find(|c| source.contains(**c))
    {
        return Some(format!(
            "{} wires the Antigravity adapter and creates directories with {call}",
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
fn only_the_antigravity_adapter_creates_managed_antigravity_homes() {
    let root = workspace_root();
    let mut host = Vec::new();
    rust_sources(&root.join("crates/codex-router-host/src"), &mut host);
    assert!(host.len() > 100, "the Host source scan must see the Host");
    let mut wiring = 0;
    for path in &host {
        let source = fs::read_to_string(path).unwrap();
        wiring += usize::from(source.contains("antigravity_account_adapter"));
        if let Some(violation) = host_source_violation(path, &source) {
            panic!("{violation}");
        }
    }
    assert!(wiring >= 2, "the Host must wire the Antigravity adapter");
    let wiring_file = root.join("crates/codex-router-host/src/harness_accounts_antigravity.rs");
    let original = fs::read_to_string(&wiring_file).unwrap();
    assert!(original.contains("LaunchEnvPolicy::ClearAndAllowlist"));
    for mutation in [
        "\nfn mkdir(p: &Path) { std::fs::DirBuilder::new().create(p).unwrap(); }",
        "\nconst STORE: &str = \"AGY_CLI_FORCE_FILE_TOKEN_STORAGE\";",
        "\nfn p(m: AntigravityHomeManager) {}",
        "\nfn q(b: &[u8]) { let _ = parse_agy_usage_json(b, 0); }",
    ] {
        let mutated = format!("{original}{mutation}");
        assert!(
            host_source_violation(&wiring_file, &mutated).is_some(),
            "mutation escaped the guard: {mutation}"
        );
    }
    let owner = fs::read_to_string(
        root.join("crates/antigravity-account-adapter/src/profile_directory.rs"),
    )
    .unwrap();
    assert!(owner.contains("DirBuilder") && owner.contains("0o700") && owner.contains("NOFOLLOW"));
    let launch =
        fs::read_to_string(root.join("crates/antigravity-account-adapter/src/launch_spec.rs"))
            .unwrap();
    assert!(launch.contains("\"AGY_CLI_FORCE_FILE_TOKEN_STORAGE\""));
}
