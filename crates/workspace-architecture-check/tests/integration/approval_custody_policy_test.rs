//! Negative layer-policy tests enforcing DEL-12 approval custody crate boundaries.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::super::{
    CargoDependency, CargoDependencyKind, CargoMetadata, CargoNode, CargoPackage, CargoResolve,
    DependencyKind, NonDevDependencyGraph,
};

fn approval_fixture_graph(
    source: &str,
    destination: &str,
    kind: DependencyKind,
) -> NonDevDependencyGraph {
    let packages: Vec<_> = [
        ("approval-ports", "switchboard-approval-ports"),
        ("approval-holder", "switchboard-approval-holder"),
        ("approval-custody", "switchboard-approval-custody"),
        ("approval-protocol", "approval-request-protocol"),
        ("run-gate", "switchboard-run-gate"),
        ("central-link", "switchboard-central-link"),
        ("acp-runtime", "acp-client-runtime"),
        ("host", "codex-router-host"),
        ("workspace-ids", "workspace-ids"),
        ("state-machine-core", "state-machine-core"),
        ("router-clock", "router-clock"),
    ]
    .into_iter()
    .map(|(id, name)| CargoPackage {
        id: id.to_owned(),
        name: name.to_owned(),
        manifest_path: PathBuf::from(format!("/workspace/{id}/Cargo.toml")),
        package_features: BTreeMap::new(),
        source: None,
        dependencies: Vec::new(),
    })
    .collect();
    let workspace_members: BTreeSet<_> = packages.iter().map(|pkg| pkg.id.clone()).collect();
    NonDevDependencyGraph::from_metadata(CargoMetadata {
        packages,
        workspace_members,
        resolve: CargoResolve {
            nodes: vec![CargoNode {
                features: BTreeSet::new(),
                id: source.to_owned(),
                deps: vec![CargoDependency {
                    pkg: destination.to_owned(),
                    dep_kinds: vec![CargoDependencyKind { kind: Some(kind) }],
                }],
            }],
        },
    })
}

#[test]
fn approval_custody_forbids_harness_link_and_host_edges() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        for (source, destination) in [
            ("acp-runtime", "approval-custody"),
            ("acp-runtime", "central-link"),
            ("approval-custody", "acp-runtime"),
            ("approval-custody", "central-link"),
            ("approval-custody", "host"),
            ("central-link", "approval-custody"),
            ("approval-ports", "approval-custody"),
            ("approval-ports", "approval-holder"),
            ("approval-ports", "acp-runtime"),
        ] {
            let graph = approval_fixture_graph(source, destination, kind);
            assert!(
                graph.check_policy().is_err(),
                "expected forbidden {kind:?} edge {source} -> {destination}"
            );
        }
    }
}

#[test]
fn approval_custody_allows_declared_downward_edges() {
    for destination in [
        "approval-protocol",
        "approval-holder",
        "approval-ports",
        "run-gate",
        "state-machine-core",
        "workspace-ids",
        "router-clock",
    ] {
        let graph = approval_fixture_graph("approval-custody", destination, DependencyKind::Normal);
        assert!(
            graph.check_policy().is_ok(),
            "expected allowed edge approval-custody -> {destination}"
        );
    }
}
