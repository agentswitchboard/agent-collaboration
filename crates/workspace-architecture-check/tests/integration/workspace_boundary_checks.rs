#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Validates declared and resolved workspace dependency boundaries.

use super::*;

fn is_collaboration(name: &str) -> bool {
    name.starts_with("collaboration-")
        || name.starts_with("message-board")
        || name.starts_with("board-")
        || name.starts_with("fleet-")
        || name.starts_with("workspace-")
        || name.starts_with("central-")
        || name.starts_with("switchboard-")
        || matches!(name, "agent-collaboration" | "agent-automation")
}
pub(in super::super) fn is_effectful(name: &str) -> bool {
    name.starts_with("tokio")
        || name.starts_with("futures")
        || name.starts_with("async-")
        || name.starts_with("sqlx")
        || name.starts_with("turso")
        || name.starts_with("rusqlite")
        || name == "libsqlite3-sys"
        || name.starts_with("worker")
        || name.starts_with("reqwest")
        || name.starts_with("hyper")
        || matches!(
            name,
            "smol" | "mio" | "durable-steps" | "runtime-primitives" | "router-clock"
        )
}
fn reachable<'a>(graph: &'a NonDevDependencyGraph, source: &'a str) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![source];
    while let Some(current) = pending.pop() {
        for (destination, _) in graph.edges.get(current).into_iter().flatten() {
            if seen.insert(destination.as_str()) {
                pending.push(destination);
            }
        }
    }
    seen
}
pub(in super::super) fn check_boundaries(
    graph: &NonDevDependencyGraph,
) -> Result<(), Box<dyn std::error::Error>> {
    for (owner, _) in [
        SESSION_EVENTS,
        SESSION_READ_SERVICE,
        SESSION_COMMAND_SERVICE,
    ] {
        let Some(source) = graph.workspace_id(owner) else {
            continue;
        };
        for id in reachable(graph, source) {
            let name = graph.names.get(id).ok_or("dependency name absent")?;
            if [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0].contains(&name.as_str()) {
                return Err(format!("DEL-10: {owner} reaches {name}").into());
            }
        }
        if owner == SESSION_EVENTS.0 {
            for id in graph.dev_edges.get(source).into_iter().flatten() {
                check_events_dev_edge(graph.names.get(id).ok_or("dependency name absent")?)?;
            }
        }
    }
    for name in [
        "collaboration-central-core",
        "collaboration-central-cloudflare",
        "collaboration-central-tokio",
    ] {
        let Some(source) = graph.workspace_id(name) else {
            continue;
        };
        for (destination, _) in graph.edges.get(source).into_iter().flatten() {
            if graph
                .names
                .get(destination)
                .is_some_and(|target| target == "collaboration-protocol")
            {
                return Err(format!(
                    "C1: {name} retains a legacy collaboration-protocol dependency"
                )
                .into());
            }
        }
    }
    for (name, allowed) in PURE_CRATES
        .into_iter()
        .chain(FLEET_PURE_CRATES)
        .chain(SESSION_READ_CRATES)
        .chain([APPROVAL_HOLDER])
    {
        let Some(source) = graph.workspace_id(name) else {
            continue;
        };
        for (destination, kind) in graph.edges.get(source).into_iter().flatten() {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            if is_effectful(target) {
                return Err(format!("BD2: {name} depends on effectful package {target}").into());
            }
            if graph.workspace_members.contains(destination) && !allowed.contains(&target.as_str())
            {
                return Err(
                    format!("BD1: forbidden {kind:?} dependency {name} -> {target}").into(),
                );
            }
        }
        check_workspace_driver_edges(graph, source)?;
    }
    link_reachability::check_link_reachability(graph)?;
    check_resolved_session_read_dev_edges(graph)?;
    check_closed_workspace_edges(
        graph,
        WORKSPACE_SERVICE,
        &["central-storage", "fleet-contracts", "workspace-model"],
    )?;
    check_job_reachability(graph, WORKSPACE_SERVICE, &["fleet-runtime"])?;
    check_job_reachability(graph, CENTRAL_CORE, &[WORKSPACE_SERVICE])?;
    check_closed_workspace_edges(graph, FLEET_ENGINE, ENGINE_EDGES)?;
    for (name, allowed) in TIMER_CRATES {
        check_closed_workspace_edges(graph, name, allowed)?;
    }
    check_closed_workspace_edges(graph, APPROVALS_LAYER.0, APPROVALS_LAYER.1)?;
    check_closed_workspace_edges(graph, MAIL_LAYER.0, MAIL_LAYER.1)?;
    check_closed_workspace_edges(graph, NOTICES_LAYER.0, NOTICES_LAYER.1)?;
    check_closed_workspace_edges(graph, DIRECTORY_LAYER.0, DIRECTORY_LAYER.1)?;
    check_closed_workspace_edges(graph, SESSION_STORE.0, SESSION_STORE.1)?;
    check_closed_workspace_edges(graph, SESSION_EVENTS.0, SESSION_EVENTS.1)?;
    check_closed_workspace_edges(graph, SESSION_REGISTRATION.0, SESSION_REGISTRATION.1)?;
    check_closed_workspace_edges(graph, SESSION_READ_SERVICE.0, SESSION_READ_SERVICE.1)?;
    check_harness_layers(graph)?;
    check_job_reachability(
        graph,
        FLEET_WAKES,
        &[FLEET_SCHEDULES, FLEET_MAIL, FLEET_NOTICES, FLEET_DIRECTORY],
    )?;
    check_job_reachability(
        graph,
        FLEET_SCHEDULES,
        &[FLEET_WAKES, FLEET_MAIL, FLEET_NOTICES, FLEET_DIRECTORY],
    )?;
    check_job_reachability(
        graph,
        FLEET_MAIL,
        &[
            FLEET_WAKES,
            FLEET_SCHEDULES,
            FLEET_TIMER_POLICY,
            FLEET_NOTICES,
            FLEET_DIRECTORY,
        ],
    )?;
    check_job_reachability(
        graph,
        FLEET_NOTICES,
        &[
            FLEET_MAIL,
            FLEET_WAKES,
            FLEET_SCHEDULES,
            FLEET_TIMER_POLICY,
            FLEET_DIRECTORY,
        ],
    )?;
    check_job_reachability(graph, FLEET_ENGINE, &[FLEET_DIRECTORY])?;
    check_job_reachability(
        graph,
        FLEET_DIRECTORY,
        &[
            LENT_TRANSACTION,
            FLEET_ACCESS,
            FLEET_ENGINE,
            FLEET_MAIL,
            FLEET_NOTICES,
            FLEET_WAKES,
            FLEET_SCHEDULES,
            FLEET_TIMER_POLICY,
            "fleet-workspace-requests",
            "fleet-runtime",
            "fleet-signin",
            "fleet-machine-login",
            "fleet-admin",
        ],
    )?;
    for (name, allowed) in [GROK_ACCOUNT_ADAPTER, CURSOR_ACCOUNT_ADAPTER] {
        check_closed_workspace_edges(graph, name, allowed)?;
    }
    for (name, _) in ACCOUNT_LAYERS {
        if let Some(root) = graph.workspace_id(name)
            && reachable(graph, root).iter().any(|id| {
                graph
                    .names
                    .get(*id)
                    .is_some_and(|s| s == "codex-router-proxy")
            })
        {
            return Err(format!("{name} reaches codex-router-proxy").into());
        }
    }
    for name in PROXY_CRATES {
        let Some(source) = graph.workspace_id(name) else {
            continue;
        };
        for destination in reachable(graph, source) {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            if is_collaboration(target) {
                return Err(
                    format!("BD4: {name} reaches collaboration dependency {target}").into(),
                );
            }
        }
    }
    Ok(())
}

const JOB_FORBIDDEN_SERVICES: &[&str] = &[
    "fleet-application",
    "collaboration-central-core",
    "collaboration-central-tokio",
    "collaboration-central-cloudflare",
    "codex-router-host",
    "codex-router-debug-hosts",
    "codex-router-tailnet-verification-host",
];

pub(super) fn check_job_reachability(
    graph: &NonDevDependencyGraph,
    job: &str,
    siblings: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(source) = graph.workspace_id(job) else {
        return Ok(());
    };
    for destination in reachable(graph, source) {
        if !graph.workspace_members.contains(destination) {
            continue;
        }
        let target = graph
            .names
            .get(destination)
            .ok_or("dependency name absent")?;
        if siblings.contains(&target.as_str()) || JOB_FORBIDDEN_SERVICES.contains(&target.as_str())
        {
            return Err(format!("BD1: forbidden reachable dependency {job} -> {target}").into());
        }
    }
    Ok(())
}

// Default feature resolution omits inactive optional dependencies. Match the
// manifest declaration's package name and path against workspace members.
pub(in super::super) fn check_declared_session_owner_edges(
    metadata: &CargoMetadata,
) -> Result<(), Box<dyn std::error::Error>> {
    let workspace_packages: Vec<_> = metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .collect();
    // Optional dependencies can be absent from the resolved pure-crate graph.
    let (contracts, allowed) = super::super::session_owner_layers::SESSION_STORE_CONTRACTS;
    if let Some(package) = workspace_packages
        .iter()
        .find(|package| package.name == contracts)
    {
        for dependency in &package.dependencies {
            let name = dependency.name.as_str();
            if is_effectful(name) || name == "nix" {
                return Err(format!("BD2: {contracts} depends on effectful package {name}").into());
            }
            if dependency.path.is_some() {
                let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
                check_closed_workspace_edge(contracts, name, kind, allowed)?;
            }
        }
    }

    for (owner, allowed) in [SESSION_STORE, SESSION_EVENTS, SESSION_REGISTRATION]
        .into_iter()
        .chain(HARNESS_LAYERS)
    {
        let package = workspace_packages
            .iter()
            .find(|package| package.name == owner)
            .ok_or_else(|| format!("closed dependency policy package missing: {owner}"))?;
        for dependency in &package.dependencies {
            let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
            if kind == DependencyKind::Dev && !is_harness_layer(owner) {
                if owner == SESSION_EVENTS.0 {
                    check_events_dev_edge(&dependency.name)?;
                }
                continue;
            }
            if let Some(path) = dependency.path.as_deref()
                && workspace_packages.iter().any(|package| {
                    package.name == dependency.name && package.manifest_path.parent() == Some(path)
                })
            {
                if kind == DependencyKind::Dev
                    && is_allowed_harness_dev_edge(owner, &dependency.name)
                {
                    continue;
                }
                check_closed_workspace_edge(owner, &dependency.name, kind, allowed)?;
            }
        }
    }
    Ok(())
}

// Only the declaration inventory sees every inactive optional dependency.
pub(in super::super) fn check_declared_session_read_edges(
    metadata: &CargoMetadata,
) -> Result<(), Box<dyn std::error::Error>> {
    let workspace_packages: Vec<_> = metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_members.contains(&package.id))
        .collect();
    for (owner, allowed_workspace) in SESSION_READ_CRATES {
        let package = workspace_packages
            .iter()
            .find(|package| package.name == owner)
            .ok_or_else(|| format!("closed dependency policy package missing: {owner}"))?;
        for dependency in &package.dependencies {
            let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
            let workspace_edge = dependency.path.as_deref().is_some_and(|path| {
                workspace_packages.iter().any(|package| {
                    package.name == dependency.name && package.manifest_path.parent() == Some(path)
                })
            });
            let registry_edge = dependency
                .source
                .as_deref()
                .is_some_and(|source| source.starts_with("registry+"))
                && dependency.path.is_none();
            let allowed: &[&str] = match (kind, workspace_edge, registry_edge) {
                (DependencyKind::Normal, true, false) => allowed_workspace,
                (DependencyKind::Normal, false, true) => {
                    allowed_session_read_normal_dependencies(owner)
                }
                (DependencyKind::Dev, false, true) => allowed_session_read_dev_dependencies(owner),
                _ => &[],
            };
            check_closed_workspace_edge(owner, &dependency.name, kind, allowed)?;
            let allowed_features: &[&str] = match dependency.name.as_str() {
                "serde" => &["derive"],
                "hegeltest" => &["static-engine"],
                _ => &[],
            };
            let uses_default_features = !(owner == "switchboard-session-payloads"
                && kind == DependencyKind::Dev
                && dependency.name == "jsonschema");
            if dependency.features != allowed_features
                || dependency.uses_default_features != uses_default_features
            {
                return Err(format!(
                    "BD1: forbidden {kind:?} feature settings {owner} -> {}: features {:?}, default features: {}",
                    dependency.name, dependency.features, dependency.uses_default_features
                ).into());
            }
        }
    }
    Ok(())
}

// Only the payloads crate reads raw JSON in production; only it validates schemas in tests.
fn allowed_session_read_normal_dependencies(owner: &str) -> &'static [&'static str] {
    match owner {
        "switchboard-session-payloads" => &["serde", "schemars", "serde_json"],
        "switchboard-session-calls" => &["serde", "schemars", "thiserror"],
        "switchboard-session-ports" => &["thiserror"],
        _ => &[],
    }
}

fn allowed_session_read_dev_dependencies(owner: &str) -> &'static [&'static str] {
    match owner {
        "switchboard-session-payloads" => &["serde_json", "serde_path_to_error", "jsonschema"],
        "switchboard-session-calls" => &["serde_json", "serde_path_to_error", "hegeltest"],
        _ => &[],
    }
}

fn check_resolved_session_read_dev_edges(
    graph: &NonDevDependencyGraph,
) -> Result<(), Box<dyn std::error::Error>> {
    for (owner, _) in SESSION_READ_CRATES {
        let Some(source) = graph.workspace_id(owner) else {
            continue;
        };
        for destination in graph.dev_edges.get(source).into_iter().flatten() {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            let allowed = if graph.workspace_members.contains(destination) {
                &[]
            } else {
                allowed_session_read_dev_dependencies(owner)
            };
            check_closed_workspace_edge(owner, target, DependencyKind::Dev, allowed)?;
        }
    }
    Ok(())
}

fn check_events_dev_edge(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    if [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0].contains(&name) {
        check_closed_workspace_edge(SESSION_EVENTS.0, name, DependencyKind::Dev, &[])?;
    }
    Ok(())
}

fn check_closed_workspace_edge(
    source: &str,
    destination: &str,
    kind: DependencyKind,
    allowed: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    if !allowed.contains(&destination) {
        return Err(format!("BD1: forbidden {kind:?} dependency {source} -> {destination}").into());
    }
    Ok(())
}

fn check_closed_workspace_edges(
    graph: &NonDevDependencyGraph,
    package: &str,
    allowed: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(source) = graph.workspace_id(package) else {
        return Ok(());
    };
    let normal_and_build = graph
        .edges
        .get(source)
        .into_iter()
        .flatten()
        .map(|(destination, kind)| (destination, *kind));
    let harness_dev = graph
        .dev_edges
        .get(source)
        .filter(|_| is_harness_layer(package))
        .into_iter()
        .flatten()
        .map(|destination| (destination, DependencyKind::Dev));
    for (destination, kind) in normal_and_build.chain(harness_dev) {
        if graph.workspace_members.contains(destination) {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            if kind == DependencyKind::Dev && is_allowed_harness_dev_edge(package, target) {
                continue;
            }
            check_closed_workspace_edge(package, target, kind, allowed)?;
        }
    }
    Ok(())
}

fn is_allowed_harness_dev_edge(package: &str, target: &str) -> bool {
    package == HARNESS_SHARED_MECHANICS.0
        && target == super::super::harness_stage_policy::REACH_TEST_SUPPORT
}

fn is_harness_layer(package: &str) -> bool {
    HARNESS_LAYERS.iter().any(|(name, _)| *name == package)
}

pub(in super::super) fn check_harness_layers(
    graph: &NonDevDependencyGraph,
) -> Result<(), Box<dyn std::error::Error>> {
    for (package, allowed) in HARNESS_LAYERS {
        check_closed_workspace_edges(graph, package, allowed)?;
        check_harness_reachability(graph, package, allowed)?;
    }
    Ok(())
}

fn check_harness_reachability(
    graph: &NonDevDependencyGraph,
    package: &str,
    allowed: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(source) = graph.workspace_id(package) else {
        return Ok(());
    };
    // A dependency's own dev edges are not part of the root package's tests.
    let test_dependencies = graph.dev_edges.get(source).into_iter().flatten();
    for root in std::iter::once(source).chain(test_dependencies.map(String::as_str)) {
        let support_root = root != source
            && graph.workspace_members.contains(root)
            && graph
                .names
                .get(root)
                .is_some_and(|target| is_allowed_harness_dev_edge(package, target));
        for destination in reachable(graph, root) {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            if package == HARNESS_CONTRACTS.0 && matches!(target.as_str(), "tokio" | "tokio-util") {
                return Err(
                    format!("BD1: forbidden reachable runtime {package} -> {target}").into(),
                );
            }
            if graph.workspace_members.contains(destination)
                && (support_root || (destination != source && !allowed.contains(&target.as_str())))
            {
                return Err(
                    format!("BD1: forbidden reachable dependency {package} -> {target}").into(),
                );
            }
        }
    }
    Ok(())
}

// Workspace-wide metadata merges unrelated features into external packages.
// Follow workspace edges here; the package-scoped trees below check full closures.
fn check_workspace_driver_edges(
    graph: &NonDevDependencyGraph,
    source: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![source];
    while let Some(current) = pending.pop() {
        if !seen.insert(current) {
            continue;
        }
        for (destination, _) in graph.edges.get(current).into_iter().flatten() {
            let target = graph
                .names
                .get(destination)
                .ok_or("dependency name absent")?;
            if is_effectful(target) {
                return Err(format!("BD2: pure workspace dependency reaches {target}").into());
            }
            if graph.workspace_members.contains(destination) {
                pending.push(destination);
            }
        }
    }
    Ok(())
}
