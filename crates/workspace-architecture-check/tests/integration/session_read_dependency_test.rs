use super::{
    CargoMetadata, DependencyKind, SESSION_READ_CRATES, check_boundaries,
    check_declared_session_read_edges, check_package_tree_output, graph,
};
use serde_json::{Value, json};

#[test]
fn private_read_resolved_graph_rejects_a_logic_edge_from_either_crate() {
    for (owner, _) in SESSION_READ_CRATES {
        for kind in [DependencyKind::Normal, DependencyKind::Build] {
            let graph = graph(&[(owner, "acp-client-runtime", kind)]);
            let rejection = check_boundaries(&graph)
                .err()
                .map(|error| error.to_string());
            assert_eq!(
                rejection,
                Some(format!(
                    "BD1: forbidden {kind:?} dependency {owner} -> acp-client-runtime"
                )),
                "the resolved graph must name the forbidden logic edge",
            );
        }
    }
}

#[test]
fn private_read_declarations_reject_an_inactive_logic_edge_by_kind() {
    for (owner, _) in SESSION_READ_CRATES {
        for (serde_kind, kind) in [
            (None, DependencyKind::Normal),
            (Some("build"), DependencyKind::Build),
            (Some("dev"), DependencyKind::Dev),
        ] {
            let metadata = metadata_with_workspace_dependency(
                owner,
                "acp-client-runtime",
                json!({
                    "name": "acp-client-runtime",
                    "kind": serde_kind,
                    "path": "/workspace/acp-client-runtime",
                    "rename": "optional-client",
                    "optional": kind != DependencyKind::Dev,
                    "features": [],
                    "uses_default_features": true
                }),
            );
            let rejection = check_declared_session_read_edges(&metadata)
                .err()
                .map(|error| error.to_string());
            assert_eq!(
                rejection,
                Some(format!(
                    "BD1: forbidden {kind:?} dependency {owner} -> acp-client-runtime"
                )),
                "the declaration scanner must name the forbidden logic edge",
            );
        }
    }
}

#[test]
fn private_read_declarations_reserve_normal_serde_json_for_payloads() {
    for (owner, _) in SESSION_READ_CRATES {
        let metadata = metadata_with_workspace_dependency(
            owner,
            "serde_json",
            json!({
                "name": "serde_json",
                "source": "registry+https://github.com/rust-lang/crates.io-index",
                "features": [],
                "uses_default_features": true,
            }),
        );
        let rejection = check_declared_session_read_edges(&metadata)
            .err()
            .map(|error| error.to_string());
        let expected = (owner != "switchboard-session-payloads")
            .then(|| format!("BD1: forbidden Normal dependency {owner} -> serde_json"));
        assert_eq!(rejection, expected, "{owner}");
    }
}

#[test]
fn private_read_declarations_allow_jsonschema_only_for_payload_tests_without_defaults() {
    for (owner, _) in SESSION_READ_CRATES {
        for (serde_kind, kind, default_features) in [
            (None, DependencyKind::Normal, false),
            (Some("build"), DependencyKind::Build, false),
            (Some("dev"), DependencyKind::Dev, false),
            (Some("dev"), DependencyKind::Dev, true),
        ] {
            let metadata = metadata_with_workspace_dependency(
                owner,
                "jsonschema",
                json!({
                    "name": "jsonschema",
                    "source": "registry+https://github.com/rust-lang/crates.io-index",
                    "kind": serde_kind,
                    "features": [],
                    "uses_default_features": default_features,
                }),
            );
            let result = check_declared_session_read_edges(&metadata);
            if owner == "switchboard-session-payloads" && kind == DependencyKind::Dev {
                if default_features {
                    let error = result.expect_err("jsonschema defaults must stay off");
                    assert!(
                        error.to_string().contains(
                            "forbidden Dev feature settings switchboard-session-payloads -> jsonschema"
                        ),
                        "{error}"
                    );
                } else {
                    assert!(result.is_ok(), "{result:?}");
                }
            } else {
                assert_eq!(
                    result.err().map(|error| error.to_string()),
                    Some(format!(
                        "BD1: forbidden {kind:?} dependency {owner} -> jsonschema"
                    )),
                );
            }
        }
    }
}

#[test]
fn private_read_declarations_check_workspace_ids_feature_settings() {
    for (owner, _) in SESSION_READ_CRATES {
        for (features, uses_default_features, expected) in [
            (json!([]), true, None),
            (json!(["wire-export"]), true, Some("wire-export")),
            (json!([]), false, Some("default features: false")),
        ] {
            let metadata = metadata_with_workspace_dependency(
                owner,
                "workspace-ids",
                json!({
                    "name": "workspace-ids",
                    "path": "/workspace/workspace-ids",
                    "features": features,
                    "uses_default_features": uses_default_features,
                }),
            );
            let result = check_declared_session_read_edges(&metadata);
            if let Some(expected) = expected {
                let error = result
                    .expect_err("the declaration gate must reject a forbidden feature setting");
                assert!(error.to_string().contains(expected), "{error}");
            } else {
                assert!(result.is_ok(), "{result:?}");
            }
        }
    }
}

#[test]
fn private_read_package_trees_reject_resolved_wire_export() {
    for (owner, _) in SESSION_READ_CRATES {
        let allowed = format!("{owner} v1\t\nworkspace-ids v1\t");
        assert!(check_package_tree_output(&allowed, &[], owner).is_ok());

        let forbidden = format!("{allowed}wire-export");
        let error = check_package_tree_output(&forbidden, &[], owner)
            .expect_err("the isolated feature gate must reject resolved workspace-ids/wire-export");
        assert!(error.to_string().contains("wire-export"), "{error}");
    }

    let central = "workspace-ids v1\twire-export\nspecta v2\tderive";
    assert!(check_package_tree_output(central, &[], "workspace-ids").is_ok());
}

#[test]
fn private_read_resolved_dev_edges_reject_logic_dependencies() {
    for (owner, _) in SESSION_READ_CRATES {
        let graph = graph(&[(owner, "acp-client-runtime", DependencyKind::Dev)]);
        let error = check_boundaries(&graph);
        assert_eq!(
            error.err().map(|rejection| rejection.to_string()),
            Some(format!(
                "BD1: forbidden Dev dependency {owner} -> acp-client-runtime"
            )),
            "the resolved dev gate must reject a workspace logic edge",
        );
    }
}

/// V12's four kinds of logic a types-only read crate must never reach.
const LOGIC_CATEGORIES: [(&str, &str); 4] = [
    ("runtime", "tokio"),
    ("database library", "sqlx-sqlite"),
    ("MCP server", "collaboration-mcp"),
    ("harness", "acp-client-runtime"),
];

#[test]
fn each_read_crate_refuses_a_runtime_a_database_the_mcp_server_and_a_harness() {
    for (owner, _) in SESSION_READ_CRATES {
        for (category, logic) in LOGIC_CATEGORIES {
            for kind in [DependencyKind::Normal, DependencyKind::Build] {
                let rejection = check_boundaries(&graph(&[(owner, logic, kind)]))
                    .err()
                    .map(|error| error.to_string());
                let expected = if matches!(logic, "tokio" | "sqlx-sqlite") {
                    format!("BD2: {owner} depends on effectful package {logic}")
                } else {
                    format!("BD1: forbidden {kind:?} dependency {owner} -> {logic}")
                };
                assert_eq!(rejection, Some(expected), "{owner} + {category} ({kind:?})");
            }
            let declared = metadata_with_workspace_dependency(
                owner,
                logic,
                json!({
                    "name": logic,
                    "path": format!("/workspace/{logic}"),
                    "features": [],
                    "uses_default_features": true
                }),
            );
            assert_eq!(
                check_declared_session_read_edges(&declared)
                    .err()
                    .map(|error| error.to_string()),
                Some(format!(
                    "BD1: forbidden Normal dependency {owner} -> {logic}"
                )),
                "{owner} + declared {category}",
            );
        }
    }
}

#[test]
fn the_read_crates_form_one_downward_chain_and_refuse_every_upward_edge() {
    let downward = graph(&[
        (
            "switchboard-session-payloads",
            "workspace-ids",
            DependencyKind::Normal,
        ),
        (
            "switchboard-session-calls",
            "switchboard-session-payloads",
            DependencyKind::Normal,
        ),
        (
            "switchboard-session-calls",
            "workspace-ids",
            DependencyKind::Normal,
        ),
        (
            "switchboard-session-ports",
            "switchboard-session-calls",
            DependencyKind::Normal,
        ),
        (
            "switchboard-session-ports",
            "switchboard-session-payloads",
            DependencyKind::Normal,
        ),
        (
            "switchboard-session-ports",
            "workspace-ids",
            DependencyKind::Normal,
        ),
    ]);
    assert!(check_boundaries(&downward).is_ok());

    for (from, to) in [
        ("switchboard-session-payloads", "switchboard-session-calls"),
        ("switchboard-session-payloads", "switchboard-session-ports"),
        ("switchboard-session-calls", "switchboard-session-ports"),
    ] {
        assert_eq!(
            check_boundaries(&graph(&[(from, to, DependencyKind::Normal)]))
                .err()
                .map(|error| error.to_string()),
            Some(format!("BD1: forbidden Normal dependency {from} -> {to}")),
            "an upward edge would make a cycle",
        );
    }
}

/// The actual direct dependencies of each read crate and of `workspace-ids`, by kind, for the
/// native, wasm and export builds. Cargo resolves each package on its own (`-p`), as a client
/// depending on it would.
#[test]
fn the_read_crates_have_exactly_their_declared_dependency_inventory() {
    use std::collections::BTreeSet;

    struct ExpectedInventory {
        package: &'static str,
        /// The feature the package's schema-generating or test-support build turns on.
        export_feature: Option<&'static str>,
        normal: &'static [&'static str],
        build: &'static [&'static str],
        dev: &'static [&'static str],
    }

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let inventory = [
        ExpectedInventory {
            package: "workspace-ids",
            export_feature: Some("wire-export"),
            normal: &["schemars", "serde", "thiserror", "uuid"],
            build: &[],
            dev: &["hegeltest", "serde_json"],
        },
        ExpectedInventory {
            package: "switchboard-session-payloads",
            export_feature: None,
            normal: &["schemars", "serde", "serde_json", "workspace-ids"],
            build: &[],
            dev: &["jsonschema", "serde_path_to_error"],
        },
        ExpectedInventory {
            package: "switchboard-session-calls",
            export_feature: None,
            normal: &[
                "schemars",
                "serde",
                "switchboard-session-payloads",
                "thiserror",
                "workspace-ids",
            ],
            build: &[],
            dev: &["hegeltest", "serde_json", "serde_path_to_error"],
        },
        ExpectedInventory {
            package: "switchboard-session-ports",
            export_feature: Some("test-support"),
            normal: &[
                "switchboard-session-calls",
                "switchboard-session-payloads",
                "thiserror",
                "workspace-ids",
            ],
            build: &[],
            dev: &[],
        },
    ];
    for ExpectedInventory {
        package,
        export_feature,
        normal,
        build,
        dev,
    } in inventory
    {
        for (view, target, features) in [
            ("native", None, None),
            ("wasm", Some("wasm32-unknown-unknown"), None),
            ("export", None, export_feature),
        ] {
            for (kind, expected) in [("normal", normal), ("build", build), ("dev", dev)] {
                let mut expected: BTreeSet<&str> = expected.iter().copied().collect();
                if package == "workspace-ids" && view == "export" && kind == "normal" {
                    // Central's schema-generating build: the TypeScript exporter, native only.
                    expected.insert("specta");
                }
                let actual = direct_dependencies(&root, package, kind, target, features);
                assert_eq!(
                    actual.iter().map(String::as_str).collect::<BTreeSet<_>>(),
                    expected,
                    "{package} {view} {kind} dependencies"
                );
            }
        }
    }
}

fn direct_dependencies(
    root: &std::path::Path,
    package: &str,
    kind: &str,
    target: Option<&str>,
    features: Option<&str>,
) -> std::collections::BTreeSet<String> {
    let mut command = std::process::Command::new("cargo");
    command.current_dir(root).args([
        "tree",
        "--locked",
        "--offline",
        "--color",
        "never",
        "-p",
        package,
        "-e",
        kind,
        "--depth",
        "1",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]);
    if let Some(target) = target {
        command.args(["--target", target]);
    }
    if let Some(features) = features {
        command.args(["--features", features]);
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "cargo tree {package} {kind}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .skip(1)
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn metadata_with_workspace_dependency(
    owner: &str,
    dependency_name: &str,
    declaration: Value,
) -> CargoMetadata {
    let mut packages: Vec<_> = SESSION_READ_CRATES
        .iter()
        .map(|(name, _)| {
            json!({
                "id": name,
                "name": name,
                "manifest_path": format!("/workspace/{name}/Cargo.toml"),
                "dependencies": if *name == owner { json!([declaration]) } else { json!([]) },
            })
        })
        .collect();
    packages.push(json!({
        "id": dependency_name,
        "name": dependency_name,
        "manifest_path": format!("/workspace/{dependency_name}/Cargo.toml"),
    }));
    serde_json::from_value(json!({
        "packages": packages,
        "workspace_members": [
            "switchboard-session-payloads",
            "switchboard-session-calls",
            "switchboard-session-ports",
            dependency_name
        ],
        "resolve": {"nodes":[]},
    }))
    .unwrap()
}
