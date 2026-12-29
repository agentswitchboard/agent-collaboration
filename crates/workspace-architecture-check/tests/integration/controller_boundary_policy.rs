//! DEL-06. Declarations see dormant edges. Rooted trees keep unrelated dev features out.
use super::{CargoMetadata, DependencyKind, harness_stage_policy::CRATES_IO, layer_policy};
use DependencyKind::{Build, Dev, Normal};
use std::{path::Path, process::Command};

type Check = Result<(), Box<dyn std::error::Error>>;
pub(super) const CONTROLLER: &str = "switchboard-harness-controller";
pub(super) const NORMAL: &[&str] = &[
    "agent-automation",
    "collaboration-contracts",
    "collaboration-protocol",
    "message-board",
    "provider-session-machines",
    "router-clock",
    "session-event-model",
    "state-machine-core",
    "switchboard-harness-contracts",
    "switchboard-harness-shared-mechanics",
    "switchboard-session-events",
    "switchboard-session-payloads",
    "switchboard-session-store-contracts",
    "workspace-ids",
];
const DEV: &[&str] = &[
    CONTROLLER,
    "reach-test-support",
    "router-clock",
    "switchboard-harness-contracts",
    "switchboard-session-store",
    "workspace-ids",
];
const REGISTRY: &[&str] = &[
    "chrono",
    "futures-util",
    "serde",
    "serde_json",
    "thiserror",
    "tokio",
    "tokio-util",
    "tracing",
    "uuid",
];
const PROVIDERS: &[&str] = &[
    "acp-client-runtime",
    "acp-provider-adapters",
    "codex-acp-adapter",
    "codex-native-integration",
];
const FORBIDDEN: &[&str] = &[
    "codex-router-host",
    "codex-router-codex",
    "codex-router-antigravity-pool",
    "codex-router-state",
    "codex-router-secret-store",
    "collaboration-runtime",
    "collaboration-service",
    "collaboration-mcp",
    "switchboard-message-custody",
    "switchboard-message-system",
    "central-link-client",
    "switchboard-machine-core-store",
    "switchboard-session-registration",
    "switchboard-approval-custody",
    "claude-account-adapter",
    "antigravity-account-adapter",
    "cursor-account-adapter",
    "grok-account-adapter",
    "codex-account-adapter",
    "switchboard-account-contracts",
    "switchboard-account-controller",
    "switchboard-account-store",
    "switchboard-account-machines",
    "switchboard-credential-custody",
    "switchboard-workspace-extensions",
];

fn direct(
    kind: DependencyKind,
    name: &str,
    workspace: bool,
    registry: bool,
    origin: &str,
) -> Check {
    let allowed = match kind {
        Normal => workspace && NORMAL.contains(&name) || registry && REGISTRY.contains(&name),
        Dev => {
            workspace && DEV.contains(&name) || registry && matches!(name, "hegeltest" | "tempfile")
        }
        Build => false,
    };
    if !allowed {
        return Err(format!("forbidden {origin} {kind:?} edge {CONTROLLER} -> {name}").into());
    }
    Ok(())
}

pub(super) fn check_metadata(data: &CargoMetadata) -> Check {
    if !layer_policy().any(|(name, allowed)| name == CONTROLLER && allowed == NORMAL) {
        return Err(format!("missing layer policy for {CONTROLLER}").into());
    }
    let members = || {
        data.packages
            .iter()
            .filter(|pkg| data.workspace_members.contains(&pkg.id) && pkg.source.is_none())
    };
    let controller = members()
        .find(|p| p.name == CONTROLLER)
        .ok_or("missing switchboard-harness-controller package")?;
    for dep in &controller.dependencies {
        let workspace = members()
            .any(|p| p.name == dep.name && dep.path.as_deref() == p.manifest_path.parent());
        direct(
            dep.kind.unwrap_or(Normal),
            &dep.name,
            workspace,
            dep.path.is_none() && dep.source.as_deref() == Some(CRATES_IO),
            "declared",
        )?;
    }
    let node = data
        .resolve
        .nodes
        .iter()
        .find(|node| node.id == controller.id)
        .ok_or("missing switchboard-harness-controller resolution")?;
    for edge in &node.deps {
        let dep = data
            .packages
            .iter()
            .find(|p| p.id == edge.pkg)
            .ok_or("unresolved controller dependency")?;
        if edge.dep_kinds.is_empty() {
            return Err(format!("missing kind: {CONTROLLER} -> {}", dep.name).into());
        }
        for kind in &edge.dep_kinds {
            direct(
                kind.kind.unwrap_or(Normal),
                &dep.name,
                data.workspace_members.contains(&dep.id) && dep.source.is_none(),
                dep.source.as_deref() == Some(CRATES_IO),
                "resolved",
            )?;
        }
    }
    Ok(())
}

fn check_tree(root: &str, edges: &str, tree: &str) -> Check {
    let mut path: Vec<&str> = Vec::new();
    let mut found = false;
    for line in tree.lines() {
        let (package, features) = line
            .split_once('|')
            .ok_or_else(|| format!("bad cargo tree line: {line}"))?;
        let depth = package.chars().take_while(char::is_ascii_digit).count();
        let (prefix, description) = package.split_at(depth);
        let level = prefix.parse::<usize>()?;
        let name = description
            .split_whitespace()
            .next()
            .ok_or("empty package")?;
        if level > path.len() || (level == 0 && (name != root || !path.is_empty())) {
            return Err(format!("unexpected {root} tree line: {line}").into());
        }
        path.truncate(level);
        found |= name == CONTROLLER;
        let forbidden = if root == CONTROLLER {
            PROVIDERS.contains(&name)
                || FORBIDDEN.contains(&name)
                || (!edges.contains("dev")
                    && matches!(
                        name,
                        "switchboard-session-store"
                            | "sqlite-storage-maintenance"
                            | "switchboard-credentials-store"
                    ))
        } else if PROVIDERS.contains(&root) {
            name == CONTROLLER
        } else {
            name.ends_with("-test-support")
                || features
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .any(|f| f == "test-support")
        };
        path.push(name);
        if forbidden {
            return Err(
                format!("forbidden {edges} path {} ({features})", path.join(" -> ")).into(),
            );
        }
    }
    if path.is_empty() || (root == "codex-router-cli" && !found) {
        return Err(format!("incomplete tree for {root}, expected {CONTROLLER} on CLI").into());
    }
    Ok(())
}

pub(in crate::crate_layers) fn check_package_trees(workspace: &Path) -> Check {
    for root in
        PROVIDERS
            .iter()
            .copied()
            .chain([CONTROLLER, "codex-router-cli", "agent-collaboration"])
    {
        let kinds: &[&str] = if PROVIDERS.contains(&root) {
            &["normal,build", "normal,dev"]
        } else if root == CONTROLLER {
            &["normal,build", "normal,build,dev"]
        } else {
            &["normal,build"]
        };
        for edges in kinds {
            let output = Command::new(env!("CARGO"))
                .current_dir(workspace)
                .args([
                    "tree",
                    "--locked",
                    "--offline",
                    "--color",
                    "never",
                    "-p",
                    root,
                    "-e",
                    edges,
                    "--prefix",
                    "depth",
                    "--format",
                    "{p}|{f}",
                ])
                .output()?;
            if !output.status.success() {
                return Err(format!(
                    "cargo tree {root}: {}",
                    String::from_utf8_lossy(&output.stderr)
                )
                .into());
            }
            check_tree(root, edges, &String::from_utf8(output.stdout)?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "controller_boundary_policy_test.rs"]
mod tests;
