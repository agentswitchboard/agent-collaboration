//! Cargo metadata rules for the link client, socket owner and one real-Central test crate.

use std::collections::BTreeSet;

use super::{
    CargoMetadata, CargoPackage, DependencyKind, ManifestDependency,
    harness_stage_policy::CRATES_IO,
};

const DEBUG_HOSTS: &str = "codex-router-debug-hosts";
const LOCAL_CENTRAL: &str = "local-central-debug-host";
const PREVIEW_HOST: &str = "preview-host";

fn gated_fixture(features: &std::collections::BTreeMap<String, Vec<String>>, alias: &str) -> bool {
    let activation = format!("dep:{alias}");
    // Cargo only accepts dep:name for optional dependencies. Require the explicit
    // edge and reject alternate routes, including weak forwarding and aliases.
    let gates = [LOCAL_CENTRAL, PREVIEW_HOST];
    features
        .iter()
        .any(|(name, entries)| gates.contains(&name.as_str()) && entries.contains(&activation))
        && features.iter().all(|(name, entries)| {
            entries.iter().all(|entry| {
                (entry == &activation && gates.contains(&name.as_str()))
                    || (entry != &activation
                        && entry != alias
                        && !gates.contains(&entry.as_str())
                        && !entry
                            .split_once('/')
                            .is_some_and(|(target, _)| target.trim_end_matches('?') == alias))
            })
        })
}

const CLIENT: &str = "central-link-client";
const DRIVER: &str = "switchboard-central-link";
const RUN_GATE: &str = "switchboard-run-gate";
const MAC_STORE: &str = "switchboard-machine-core-store";
const LEASE: &str = "switchboard-link-lease";
const ENROLLMENT: &str = "switchboard-machine-enrollment";
const ENROLLMENT_STORE: &str = "switchboard-machine-enrollment-store";
const REAL_TEST: &str = "switchboard-central-link-test";
const HOST: &str = "codex-router-host";
const MESSAGE_SYSTEM: &str = "switchboard-message-system";
const TOKIO_CENTRAL: &str = "collaboration-central-tokio";
const CLOCK_SOURCE: &str = "git+https://github.com/agent-collaboration/agent-fleet-sync.git?rev=b75d072c116afa46cfa82facd34db6317f380687";

#[path = "central_link_features.rs"]
mod central_link_features;

type PolicyError = Box<dyn std::error::Error>;

#[derive(Clone, Copy)]
struct Edge {
    name: &'static str,
    external_source: Option<&'static str>,
    features: &'static [&'static str],
    defaults: bool,
}

const fn workspace(name: &'static str, features: &'static [&'static str]) -> Edge {
    Edge {
        name,
        external_source: None,
        features,
        defaults: true,
    }
}

const fn registry(name: &'static str, defaults: bool, features: &'static [&'static str]) -> Edge {
    Edge {
        name,
        external_source: Some(CRATES_IO),
        features,
        defaults,
    }
}

const CLIENT_NORMAL: &[Edge] = &[
    workspace("central-link-protocol", &[]),
    workspace("workspace-ids", &[]),
    workspace("workspace-model", &[]),
    workspace("router-clock", &[]),
    registry("serde_json", true, &[]),
    registry("thiserror", true, &[]),
    registry("tokio", false, &["sync"]),
    registry("uuid", true, &["v5", "v7"]),
];
const CLIENT_DEV: &[Edge] = &[
    workspace("central-link-protocol", &["test-support"]),
    workspace("router-clock", &["test-support"]),
];
const DRIVER_NORMAL: &[Edge] = &[
    registry("tracing", true, &[]),
    workspace(CLIENT, &[]),
    workspace("central-link-protocol", &[]),
    workspace("router-clock", &[]),
    workspace("state-machine-core", &[]),
    workspace(RUN_GATE, &[]),
    workspace("workspace-ids", &[]),
    workspace("workspace-model", &[]),
    registry("serde_json", true, &[]),
    registry("futures-util", false, &["sink", "std"]),
    registry("http-body-util", true, &[]),
    registry("hyper", true, &["http1", "http2", "client", "server"]),
    registry(
        "hyper-rustls",
        false,
        &["aws-lc-rs", "http1", "http2", "tls12", "webpki-roots"],
    ),
    // The process provider is aws-lc-rs preferring X25519MLKEM768 (pq-cryptography/DEL-03).
    registry(
        "rustls",
        false,
        &["aws_lc_rs", "prefer-post-quantum", "std", "tls12"],
    ),
    registry(
        "hyper-util",
        true,
        &[
            "client",
            "client-legacy",
            "server",
            "http1",
            "http2",
            "tokio",
        ],
    ),
    registry("log", true, &[]),
    registry("tower-service", true, &[]),
    registry(
        "tokio",
        true,
        &[
            "rt-multi-thread",
            "macros",
            "net",
            "time",
            "sync",
            "signal",
            "process",
            "io-util",
        ],
    ),
    registry(
        "tokio-tungstenite",
        false,
        &["connect", "rustls-tls-webpki-roots"],
    ),
];
const DRIVER_DEV: &[Edge] = &[
    workspace("router-clock", &["test-support"]),
    // Local TLS peers and the provider owner, for the dialer's post-quantum proof.
    workspace("outbound-tls-peer-test-support", &[]),
    workspace("switchboard-outbound-tls", &[]),
    registry("hegeltest", true, &["static-engine"]),
    registry("tracing-subscriber", true, &["env-filter", "fmt", "json"]),
];
const LEASE_NORMAL: &[Edge] = &[
    registry("tracing", true, &[]),
    workspace(CLIENT, &[]),
    workspace(DRIVER, &[]),
    workspace(ENROLLMENT, &[]),
    workspace("router-clock", &[]),
    registry(
        "tokio",
        true,
        &[
            "rt-multi-thread",
            "macros",
            "net",
            "time",
            "sync",
            "signal",
            "process",
            "io-util",
        ],
    ),
];
const LEASE_DEV: &[Edge] = &[
    workspace("router-clock", &["test-support"]),
    registry("hegeltest", true, &["static-engine"]),
];
const HOST_FIXTURE_DEV: &[Edge] = &[
    workspace(DRIVER, &["test-support"]),
    workspace(LEASE, &[]),
    workspace(ENROLLMENT, &[]),
    workspace(ENROLLMENT_STORE, &["test-support"]),
    workspace(MESSAGE_SYSTEM, &["test-support"]),
];
const REAL_TEST_DEV: &[Edge] = &[
    registry("hegeltest", true, &["static-engine"]),
    registry("axum", false, &["http1", "tokio"]),
    registry("tungstenite", false, &[]),
    workspace(DRIVER, &["test-support"]),
    workspace(CLIENT, &[]),
    workspace("central-link-protocol", &[]),
    workspace("central-storage", &[]),
    workspace("router-clock", &["test-support"]),
    workspace(TOKIO_CENTRAL, &["test-support"]),
    Edge {
        name: "runtime-primitives",
        external_source: Some(CLOCK_SOURCE),
        features: &[],
        defaults: false,
    },
    workspace("fleet-runtime", &["test-support"]),
    workspace("switchboard-credentials-store", &[]),
    workspace(MAC_STORE, &["test-support"]),
    workspace(LEASE, &[]),
    // The scripted loopback sign-in client, so renewal runs the real 30-second sign-in wait.
    workspace(ENROLLMENT, &["test-support"]),
    workspace(ENROLLMENT_STORE, &["test-support"]),
    workspace("switchboard-message-custody", &[]),
    workspace("switchboard-message-system", &["test-support"]),
    // The Central tool port, to drive the real message system as the tools do.
    workspace("central-tool-port", &[]),
    workspace("workspace-ids", &[]),
    workspace("workspace-model", &[]),
    registry(
        "tokio",
        true,
        &[
            "rt-multi-thread",
            "macros",
            "net",
            "time",
            "sync",
            "signal",
            "process",
            "io-util",
        ],
    ),
    registry(
        "reqwest",
        false,
        &["blocking", "rustls-tls-webpki-roots-no-provider"],
    ),
    registry(
        "rustls",
        false,
        &["aws_lc_rs", "prefer-post-quantum", "std", "tls12"],
    ),
    // Its tests install the process TLS provider before any client, as each entry does.
    workspace("switchboard-outbound-tls", &[]),
    registry("serde_json", true, &[]),
    registry("tempfile", true, &[]),
    registry("turmoil", true, &[]),
    workspace(
        "collaboration-central-conformance",
        &["signin-test-support", "session-link-test-support"],
    ),
];

fn edges(owner: &str, kind: DependencyKind) -> &[Edge] {
    match (owner, kind) {
        (CLIENT, DependencyKind::Normal) => CLIENT_NORMAL,
        (CLIENT, DependencyKind::Dev) => CLIENT_DEV,
        (DRIVER, DependencyKind::Normal) => DRIVER_NORMAL,
        (DRIVER, DependencyKind::Dev) => DRIVER_DEV,
        (LEASE, DependencyKind::Normal) => LEASE_NORMAL,
        (LEASE, DependencyKind::Dev) => LEASE_DEV,
        (REAL_TEST, DependencyKind::Dev) => REAL_TEST_DEV,
        (HOST, DependencyKind::Dev) => HOST_FIXTURE_DEV,
        _ => &[],
    }
}

fn workspace_package(metadata: &CargoMetadata, package: &CargoPackage) -> bool {
    package.source.is_none() && metadata.workspace_members.contains(&package.id)
}

fn declared_source_is_exact(
    metadata: &CargoMetadata,
    dependency: &ManifestDependency,
    edge: Edge,
) -> bool {
    if let Some(source) = edge.external_source {
        dependency.path.is_none()
            && dependency
                .source
                .as_deref()
                .and_then(|value| value.split('#').next())
                == Some(source)
    } else {
        dependency.source.is_none()
            && dependency.path.as_deref().is_some_and(|path| {
                metadata.packages.iter().any(|package| {
                    workspace_package(metadata, package)
                        && package.name == edge.name
                        && package.manifest_path.parent() == Some(path)
                })
            })
    }
}

fn check_declaration(
    metadata: &CargoMetadata,
    package: &CargoPackage,
    dependency: &ManifestDependency,
) -> Result<(), PolicyError> {
    let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
    let allowed = edges(&package.name, kind)
        .iter()
        .find(|edge| edge.name == dependency.name);
    let Some(edge) = allowed.filter(|edge| declared_source_is_exact(metadata, dependency, **edge))
    else {
        return Err(format!(
            "BD1: forbidden link declared {kind:?} dependency {} -> {}",
            package.name, dependency.name
        )
        .into());
    };
    let actual: BTreeSet<_> = dependency.features.iter().map(String::as_str).collect();
    let expected: BTreeSet<_> = edge.features.iter().copied().collect();
    if actual != expected || dependency.uses_default_features != edge.defaults {
        return Err(format!(
            "BD1: forbidden link declared features {} -> {}",
            package.name, dependency.name
        )
        .into());
    }
    Ok(())
}

fn test_constructor_scope(
    metadata: &CargoMetadata,
    package: &CargoPackage,
) -> Result<(), PolicyError> {
    for dependency in &package.dependencies {
        let feature_enabled = dependency
            .features
            .iter()
            .any(|feature| feature == "test-support");
        if package.name == HOST
            && HOST_FIXTURE_DEV
                .iter()
                .any(|edge| edge.name == dependency.name)
            && !(dependency.name == MESSAGE_SYSTEM
                && dependency.kind.unwrap_or(DependencyKind::Normal) == DependencyKind::Normal
                && !feature_enabled)
        {
            check_declaration(metadata, package, dependency)?;
            continue;
        }
        let test_api = match dependency.name.as_str() {
            DRIVER => "the link's loopback test constructor",
            MAC_STORE => "the inbox commit pause",
            ENROLLMENT_STORE => "the enrollment store test Keychain",
            MESSAGE_SYSTEM => "the enrolled message system fixture",
            _ => continue,
        };
        // Central's native host tests run the Router's real link client against their own
        // sign-in harness (sessions/DEL-23), so they may enable the link's loopback
        // constructor as a dev edge; nothing else of the real-Central test crate's is open.
        if package.name == DEBUG_HOSTS
            && matches!(
                dependency.name.as_str(),
                DRIVER | MESSAGE_SYSTEM | ENROLLMENT_STORE
            )
            && dependency.kind.unwrap_or(DependencyKind::Normal) == DependencyKind::Normal
            && dependency.features == ["test-support"]
            && declared_source_is_exact(
                metadata,
                dependency,
                workspace(
                    match dependency.name.as_str() {
                        DRIVER => DRIVER,
                        MESSAGE_SYSTEM => MESSAGE_SYSTEM,
                        _ => ENROLLMENT_STORE,
                    },
                    &["test-support"],
                ),
            )
            && dependency.rename.is_none()
            && gated_fixture(&package.package_features, &dependency.name)
        {
            continue;
        }
        let journey_dev = package.name == TOKIO_CENTRAL
            && dependency.name == DRIVER
            && dependency.kind == Some(DependencyKind::Dev);
        if feature_enabled
            && !journey_dev
            && (package.name != REAL_TEST || dependency.kind != Some(DependencyKind::Dev))
        {
            return Err(format!("BD1: {} enables {test_api}", package.name,).into());
        }
    }
    Ok(())
}

fn check_resolved(metadata: &CargoMetadata, package: &CargoPackage) -> Result<(), PolicyError> {
    let node = metadata
        .resolve
        .nodes
        .iter()
        .find(|node| node.id == package.id)
        .ok_or("link policy resolved package missing")?;
    for dependency in &node.deps {
        let target = metadata
            .packages
            .iter()
            .find(|target| target.id == dependency.pkg)
            .ok_or("link policy dependency package missing")?;
        for resolved in &dependency.dep_kinds {
            let kind = resolved.kind.unwrap_or(DependencyKind::Normal);
            if !edges(&package.name, kind).iter().any(|edge| {
                target.name == edge.name
                    && if let Some(source) = edge.external_source {
                        target
                            .source
                            .as_deref()
                            .and_then(|value| value.split('#').next())
                            == Some(source)
                    } else {
                        workspace_package(metadata, target)
                    }
            }) {
                return Err(format!(
                    "BD1: forbidden link resolved {kind:?} dependency {} -> {}",
                    package.name, target.name
                )
                .into());
            }
        }
    }
    Ok(())
}

fn check_shipped_closure(metadata: &CargoMetadata, root: &CargoPackage) -> Result<(), PolicyError> {
    let mut pending = vec![root.id.as_str()];
    let mut visited = BTreeSet::new();
    let mut tungstenite = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let package = metadata
            .packages
            .iter()
            .find(|package| package.id == id)
            .ok_or("link policy closure package missing")?;
        match package.name.as_str() {
            "collaboration-central-tokio"
            | "collaboration-central-cloudflare"
            | "collaboration-central-core"
            | "collaboration-central-conformance" => {
                return Err(format!(
                    "BD1: shipped {} reaches Central server package {}",
                    root.name, package.name
                )
                .into());
            }
            "reqwest-websocket" | "native-tls" | "openssl" | "openssl-sys" => {
                return Err(format!(
                    "BD1: shipped {} reaches forbidden transport {}",
                    root.name, package.name
                )
                .into());
            }
            "tungstenite" => {
                tungstenite.insert(id);
            }
            _ => {}
        }
        let node = metadata
            .resolve
            .nodes
            .iter()
            .find(|node| node.id == id)
            .ok_or("link policy closure resolve node missing")?;
        pending.extend(
            node.deps
                .iter()
                .filter(|dependency| {
                    dependency
                        .dep_kinds
                        .iter()
                        .any(|kind| kind.kind != Some(DependencyKind::Dev))
                })
                .map(|dependency| dependency.pkg.as_str()),
        );
    }
    if tungstenite.len() > 1 {
        return Err(format!(
            "BD1: shipped {} resolves multiple tungstenite versions",
            root.name
        )
        .into());
    }
    Ok(())
}

pub(super) fn check(metadata: &CargoMetadata) -> Result<(), PolicyError> {
    for package in metadata
        .packages
        .iter()
        .filter(|package| workspace_package(metadata, package))
    {
        for dependency in &package.dependencies {
            if dependency.name == RUN_GATE {
                let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
                if !matches!(
                    (package.name.as_str(), kind),
                    (
                        DRIVER | "switchboard-approval-holder" | "switchboard-approval-custody",
                        DependencyKind::Normal
                    ) | ("workspace-architecture-check", DependencyKind::Dev)
                ) {
                    return Err(format!(
                        "BD1: forbidden {kind:?} dependency {} -> {RUN_GATE}",
                        package.name
                    )
                    .into());
                }
            }
        }
        test_constructor_scope(metadata, package)?;
        if matches!(package.name.as_str(), CLIENT | DRIVER | LEASE | REAL_TEST) {
            for dependency in &package.dependencies {
                check_declaration(metadata, package, dependency)?;
            }
            check_resolved(metadata, package)?;
            check_shipped_closure(metadata, package)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "central_link_dependency_policy_test.rs"]
mod tests;
