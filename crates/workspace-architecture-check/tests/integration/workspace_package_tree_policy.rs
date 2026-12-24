//! Package-scoped native and Wasm checks for backend and runtime dependencies.
use super::{
    ACCOUNT_CONTRACTS, ACCOUNT_CONTROLLER, ACCOUNT_MACHINES, ACCOUNT_STORE,
    ANTIGRAVITY_ACCOUNT_ADAPTER, CENTRAL_WORKER, CLAUDE_ACCOUNT_ADAPTER, CREDENTIAL_CUSTODY,
    CURSOR_ACCOUNT_ADAPTER, FLEET_ACCESS, FLEET_DIRECTORY, FLEET_ENGINE, FLEET_MAIL, FLEET_NOTICES,
    FLEET_PURE_CRATES, FLEET_SCHEDULES, FLEET_TIMER_POLICY, FLEET_WAKES, GROK_ACCOUNT_ADAPTER,
    LENT_TRANSACTION, PURE_CRATES, REQUEST_LOG, SESSION_EVENTS, SESSION_READ_CRATES, SESSION_STORE,
    SESSION_STORE_CONTRACTS, TIMER_CRATES, WORKSPACE_SERVICE, is_effectful,
};
use std::{collections::BTreeSet, path::Path, process::Command};

pub(super) const SERVICE_SUPPORT_PACKAGES: &[&str] = &[
    "sqlx",
    "sqlx-core",
    "sqlx-macros",
    "sqlx-macros-core",
    "futures-core",
    "futures-intrusive",
    "futures-io",
    "futures-sink",
    "futures-task",
    "futures-util",
];
const FLEET_WASM_TARGET: &str = "wasm32-unknown-unknown";
// Chrono's wasm support reaches these runtime-independent helpers via js-sys.
const FLEET_WASM_SUPPORT_PACKAGES: &[&str] = &["futures-core", "futures-task", "futures-util"];

/// Workspace metadata merges features from unrelated roots (notably uuid's wasm
/// support). A package-scoped tree checks the actual pure-rule dependency closure.
pub(in crate::crate_layers) fn check_workspace_package_trees(
    workspace_root: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    crate::crate_layers::controller_boundary_policy::check_package_trees(workspace_root)?;
    for package_name in PURE_CRATES
        .into_iter()
        .chain(FLEET_PURE_CRATES)
        .chain(SESSION_READ_CRATES)
        .map(|(package_name, _)| package_name)
        .chain([
            SESSION_EVENTS.0,
            ACCOUNT_CONTROLLER.0,
            CREDENTIAL_CUSTODY.0,
            CLAUDE_ACCOUNT_ADAPTER.0,
            ANTIGRAVITY_ACCOUNT_ADAPTER.0,
            GROK_ACCOUNT_ADAPTER.0,
            CURSOR_ACCOUNT_ADAPTER.0,
            LENT_TRANSACTION,
            FLEET_ACCESS,
            FLEET_ENGINE,
            FLEET_MAIL,
            REQUEST_LOG,
            FLEET_NOTICES,
            FLEET_DIRECTORY,
            WORKSPACE_SERVICE,
        ])
        .chain(
            TIMER_CRATES
                .into_iter()
                .map(|(package_name, _)| package_name),
        )
    {
        check_package_targets(workspace_root, package_name)?;
    }
    check_package_tree(workspace_root, CENTRAL_WORKER, Some(FLEET_WASM_TARGET))
}

pub(super) fn check_package_targets(
    workspace_root: &Path,
    package_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    check_package_tree(workspace_root, package_name, None)?;
    if matches!(
        package_name,
        LENT_TRANSACTION
            | WORKSPACE_SERVICE
            | FLEET_ACCESS
            | FLEET_DIRECTORY
            | FLEET_ENGINE
            | FLEET_MAIL
            | REQUEST_LOG
            | FLEET_NOTICES
            | FLEET_WAKES
            | FLEET_SCHEDULES
            | FLEET_TIMER_POLICY
    ) || [ACCOUNT_CONTRACTS.0, ACCOUNT_MACHINES.0].contains(&package_name)
        || FLEET_PURE_CRATES
            .iter()
            .any(|(dependency_name, _)| *dependency_name == package_name)
        || SESSION_READ_CRATES
            .iter()
            .any(|(name, _)| *name == package_name)
    {
        check_package_tree(workspace_root, package_name, Some(FLEET_WASM_TARGET)).map_err(
            |error| format!("{package_name} dependency tree for {FLEET_WASM_TARGET}: {error}"),
        )?;
    }
    Ok(())
}

pub(super) fn check_package_tree(
    workspace_root: &Path,
    package_name: &str,
    target_triple: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut cargo_tree_command = Command::new("cargo");
    cargo_tree_command.args([
        "tree",
        "--color",
        "never",
        "--locked",
        "--offline",
        "-p",
        package_name,
        "-e",
        if package_name == SESSION_EVENTS.0 {
            "normal,build,dev"
        } else {
            "normal,build"
        },
        "--prefix",
        "none",
        "--format",
        // Cargo appends its repeat marker after the formatted columns.
        "{p}\t{f}\t",
    ]);
    if let Some(target_triple) = target_triple {
        cargo_tree_command.args(["--target", target_triple]);
    }
    let cargo_tree_output = cargo_tree_command.current_dir(workspace_root).output()?;
    if !cargo_tree_output.status.success() {
        return Err(format!(
            "pure dependency tree failed: {}",
            String::from_utf8_lossy(&cargo_tree_output.stderr)
        )
        .into());
    }
    let allowed_support_packages = if matches!(
        package_name,
        WORKSPACE_SERVICE
            | FLEET_ENGINE
            | FLEET_MAIL
            | REQUEST_LOG
            | FLEET_NOTICES
            | FLEET_WAKES
            | FLEET_SCHEDULES
    ) {
        SERVICE_SUPPORT_PACKAGES
    } else if target_triple == Some(FLEET_WASM_TARGET) {
        FLEET_WASM_SUPPORT_PACKAGES
    } else {
        &[]
    };
    check_package_tree_output(
        &String::from_utf8(cargo_tree_output.stdout)?,
        allowed_support_packages,
        package_name,
    )
}
pub(super) fn check_package_tree_output(
    dependency_tree: &str,
    allowed_support_packages: &[&str],
    package_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    if [
        SESSION_EVENTS.0,
        CREDENTIAL_CUSTODY.0,
        CLAUDE_ACCOUNT_ADAPTER.0,
        ANTIGRAVITY_ACCOUNT_ADAPTER.0,
    ]
    .contains(&package_name)
        && dependency_tree.split_whitespace().next() != Some(package_name)
    {
        return Err(format!("missing {package_name} dependency tree root").into());
    }
    let private_read_root = SESSION_READ_CRATES
        .iter()
        .any(|(name, _)| *name == package_name);
    for package_line in dependency_tree.lines() {
        let (package_identity, enabled_features) =
            package_line.split_once('\t').unwrap_or((package_line, ""));
        let Some(dependency_name) = package_identity.split_whitespace().next() else {
            continue;
        };
        if package_name == SESSION_EVENTS.0 {
            if [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0].contains(&dependency_name) {
                return Err(
                    format!("{package_name} reaches forbidden package {dependency_name}").into(),
                );
            }
            continue;
        }
        if [GROK_ACCOUNT_ADAPTER.0, CURSOR_ACCOUNT_ADAPTER.0].contains(&package_name) {
            let features = parse_cargo_tree_features(enabled_features);
            if dependency_name.starts_with("codex-router-")
                || dependency_name == "acp-provider-adapters"
                || (dependency_name != package_name
                    && dependency_name.ends_with("-account-adapter"))
                || (dependency_name == CREDENTIAL_CUSTODY.0
                    && (features.contains("keychain-test-guard")
                        || features.contains("test-support")))
            {
                return Err(format!(
                    "{package_name} reaches forbidden dependency or feature {package_line}"
                )
                .into());
            }
            continue;
        }
        if package_name == CREDENTIAL_CUSTODY.0 {
            let features = parse_cargo_tree_features(enabled_features);
            if matches!(
                dependency_name,
                "codex-router-secret-store" | "codex-router-proxy" | "ring" | "sha2" | "tokio"
            ) || dependency_name.starts_with("sqlx")
                || features.contains("keychain-test-guard")
                || features.contains("test-support")
            {
                return Err(
                    format!("forbidden custody dependency or features: {package_line}").into(),
                );
            }
            continue;
        }
        if package_name == CLAUDE_ACCOUNT_ADAPTER.0 {
            check_claude_adapter_line(package_line, dependency_name, enabled_features)?;
            continue;
        }
        if package_name == ANTIGRAVITY_ACCOUNT_ADAPTER.0 {
            check_antigravity_adapter_line(package_line, dependency_name, enabled_features)?;
            continue;
        }
        if private_read_root {
            check_session_read_tree_features(package_name, dependency_name, enabled_features)?;
        }
        if [
            ACCOUNT_CONTRACTS.0,
            ACCOUNT_MACHINES.0,
            ACCOUNT_CONTROLLER.0,
        ]
        .contains(&package_name)
            && (matches!(dependency_name, "fleet-identity-protocol" | "message-board")
                || dependency_name == ACCOUNT_STORE.0
                || matches!(
                    dependency_name,
                    "switchboard-session-store" | "sqlx" | "collaboration-protocol"
                )
                || dependency_name.starts_with("sqlx-")
                || dependency_name.starts_with("codex-router-")
                || dependency_name.contains("harness")
                || dependency_name.ends_with("-adapter")
                || dependency_name.ends_with("-adapters"))
        {
            return Err(format!("BD1: {package_name} reaches {dependency_name}").into());
        }
        // The controller composes RuntimeClock, whose native implementation uses Tokio.
        // Only the two portable account crates have the pure and Wasm obligations.
        if package_name == ACCOUNT_CONTROLLER.0 {
            continue;
        }
        if package_name == LENT_TRANSACTION {
            if dependency_name.starts_with("sqlx-") && dependency_name != "sqlx-core" {
                return Err(format!(
                    "{LENT_TRANSACTION} reaches SQLx backend or tooling {dependency_name}"
                )
                .into());
            }
            continue;
        }
        if package_name == CENTRAL_WORKER {
            if matches!(dependency_name, "sqlx-sqlite" | "libsqlite3-sys") {
                return Err(format!(
                    "R1: Cloudflare reaches stock SQLite through {dependency_name}"
                )
                .into());
            }
            continue;
        }
        if !is_effectful(dependency_name) || allowed_support_packages.contains(&dependency_name) {
            continue;
        }
        if matches!(
            package_name,
            FLEET_ACCESS
                | FLEET_ENGINE
                | FLEET_MAIL
                | REQUEST_LOG
                | FLEET_NOTICES
                | FLEET_WAKES
                | FLEET_SCHEDULES
        ) && dependency_name == "tokio"
        {
            let runtime_features = enabled_features
                .strip_suffix(" (*)")
                .unwrap_or(enabled_features)
                .trim();
            if matches!(runtime_features, "" | "sync") {
                continue;
            }
            return Err(format!(
                "BD2: {package_name} reaches Tokio features {runtime_features}; only sync is allowed"
            )
            .into());
        }
        return Err(format!("BD2: pure rules transitively reach {dependency_name}").into());
    }
    Ok(())
}

fn check_claude_adapter_line(
    package_line: &str,
    dependency_name: &str,
    enabled_features: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let features = parse_cargo_tree_features(enabled_features);
    if matches!(
        dependency_name,
        "codex-router-proxy"
            | "codex-router-secret-store"
            | "codex-router-host"
            | "claude-sdk-harness"
            | "acp-client-runtime"
            | "acp-provider-adapters"
            | "codex-account-adapter"
            | "fleet-identity-protocol"
            | "message-board"
            | "ring"
            | "sha2"
    ) || dependency_name == ACCOUNT_STORE.0
        || dependency_name == ACCOUNT_CONTROLLER.0
        || dependency_name.starts_with("sqlx")
        || features.contains("keychain-test-guard")
        || features.contains("test-support")
    {
        return Err(
            format!("forbidden Claude adapter dependency or features: {package_line}").into(),
        );
    }
    Ok(())
}

/// The Antigravity adapter's whole normal and build closure: no legacy pool, proxy,
/// secret store or state crate, no Host or provider adapters, no sibling account adapter,
/// no chrono, no legacy crypto, no SQLx and no custody test features.
fn check_antigravity_adapter_line(
    package_line: &str,
    dependency_name: &str,
    enabled_features: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let features = parse_cargo_tree_features(enabled_features);
    if matches!(
        dependency_name,
        "codex-router-antigravity-pool"
            | "codex-router-proxy"
            | "codex-router-secret-store"
            | "codex-router-state"
            | "codex-router-host"
            | "acp-client-runtime"
            | "acp-provider-adapters"
            | "codex-account-adapter"
            | "claude-account-adapter"
            | "fleet-identity-protocol"
            | "message-board"
            | "chrono"
            | "ring"
            | "sha2"
    ) || dependency_name == ACCOUNT_STORE.0
        || dependency_name == ACCOUNT_CONTROLLER.0
        || dependency_name.starts_with("sqlx")
        || features.contains("keychain-test-guard")
        || features.contains("test-support")
    {
        return Err(format!(
            "forbidden Antigravity adapter dependency or features: {package_line}"
        )
        .into());
    }
    Ok(())
}

fn check_session_read_tree_features(
    root: &str,
    dependency: &str,
    enabled_features: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let allowed: &[&str] = match dependency {
        "workspace-ids" => &[],
        "schemars" => &["default", "derive", "schemars_derive", "std"],
        "serde" => &["alloc", "default", "derive", "serde_derive", "std"],
        "thiserror" => &["default", "std"],
        // A read crate reached from another arrives without features, `test-support` included.
        name if SESSION_READ_CRATES
            .iter()
            .any(|(read_crate, _)| *read_crate == name) =>
        {
            &[]
        }
        name if name == "specta" || name.starts_with("specta-") => {
            return Err(format!("BD1: {root} reaches schema export package {dependency}").into());
        }
        _ => return Ok(()),
    };
    let actual = parse_cargo_tree_features(enabled_features);
    let allowed = allowed.iter().copied().collect();
    if actual != allowed {
        return Err(format!(
            "BD1: forbidden resolved features {root} -> {dependency}: {actual:?}, expected {allowed:?}"
        ).into());
    }
    Ok(())
}

fn parse_cargo_tree_features(enabled_features: &str) -> BTreeSet<&str> {
    let feature_list = enabled_features
        .split_once(['\t', ' '])
        .map_or(enabled_features, |(features, _)| features);
    feature_list
        .split(',')
        .filter(|feature| !feature.is_empty())
        .collect()
}

#[cfg(test)]
#[path = "workspace_package_tree_policy_test.rs"]
mod tests;
