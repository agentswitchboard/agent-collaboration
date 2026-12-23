use super::{
    ACCOUNT_CONTROLLER, CREDENTIAL_CUSTODY, CURSOR_ACCOUNT_ADAPTER, DependencyKind,
    GROK_ACCOUNT_ADAPTER, check_package_tree_output, graph, production_tree,
};
use std::path::Path;

#[test]
fn managed_adapters_reject_reverse_edges_including_transitive_dependencies() {
    for (adapter, _) in [GROK_ACCOUNT_ADAPTER, CURSOR_ACCOUNT_ADAPTER] {
        for kind in [DependencyKind::Normal, DependencyKind::Build] {
            assert!(
                graph(&[(ACCOUNT_CONTROLLER.0, adapter, kind)])
                    .check_policy()
                    .is_err()
            );
            for forbidden in [
                "codex-router-proxy",
                "codex-router-antigravity-pool",
                "codex-router-secret-store",
                "codex-router-host",
                "acp-provider-adapters",
            ] {
                let error =
                    super::check_boundaries(&graph(&[(adapter, forbidden, kind)])).unwrap_err();
                assert!(error.to_string().contains(forbidden), "{error}");
                let tree = format!("{adapter} v1\nintermediate v1\n{forbidden} v1");
                assert!(check_package_tree_output(&tree, &[], adapter).is_err());
            }
        }
    }
}

#[test]
fn no_workspace_member_unifies_custody_test_features() {
    for target in ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"] {
        for package in [
            GROK_ACCOUNT_ADAPTER.0,
            CURSOR_ACCOUNT_ADAPTER.0,
            "codex-router-host",
            "codex-router-cli",
            "agent-collaboration",
        ] {
            let tree = production_tree(package, target);
            let mut found = false;
            for line in tree
                .lines()
                .filter(|line| line.split_whitespace().next() == Some(CREDENTIAL_CUSTODY.0))
            {
                found = true;
                assert!(
                    !line
                        .split('|')
                        .nth(1)
                        .unwrap()
                        .split(',')
                        .any(|f| matches!(f, "test-support" | "keychain-test-guard")),
                    "{package} {target}: {line}"
                );
            }
            assert!(
                found || package == "agent-collaboration",
                "missing custody in {package} {target}"
            );
        }
    }
}

#[test]
fn managed_home_and_cli_ownership_stays_outside_host() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../codex-router-host/src");
    let mut pending = vec![root];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if !path.extension().is_some_and(|ext| ext == "rs")
                || path.ends_with("test_support")
                || path.to_string_lossy().ends_with("_test.rs")
            {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let compact = source.split_whitespace().collect::<String>();
            assert!(
                !compact.contains("Command::new(\"grok\")")
                    && !compact.contains("Command::new(\"agent\")"),
                "{}",
                path.display()
            );
            assert!(
                !(compact.contains("create_dir_all") && compact.contains("harness-profiles")),
                "{}",
                path.display()
            );
        }
    }
}
