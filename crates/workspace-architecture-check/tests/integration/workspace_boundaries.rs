//! BD1's closed workspace dependencies and BD4's transitive proxy boundary.
use super::{CargoMetadata, DependencyKind, NonDevDependencyGraph};
use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::path::Path;

#[path = "workspace_package_tree_policy.rs"]
mod workspace_package_tree_policy;
pub(super) use workspace_package_tree_policy::check_workspace_package_trees;
#[cfg(test)]
use workspace_package_tree_policy::{
    SERVICE_SUPPORT_PACKAGES, check_package_targets, check_package_tree, check_package_tree_output,
};

use super::session_owner_layers::{
    SESSION_COMMAND_SERVICE, SESSION_EVENTS, SESSION_READ_SERVICE, SESSION_REGISTRATION,
    SESSION_STORE, SESSION_STORE_CONTRACTS,
};

#[path = "link_reachability.rs"]
mod link_reachability;

#[cfg(test)]
#[path = "job_layer_tests.rs"]
mod job_layer_tests;

pub(super) const FLEET_PURE_CRATES: [(&str, &[&str]); 4] = [
    (FLEET_RPC, &[]),
    (APPROVAL_REQUEST_PROTOCOL, &["workspace-ids"]),
    (
        "fleet-runtime-ports",
        &["central-engine-model", "central-storage", "workspace-ids"],
    ),
    (
        "fleet-contracts",
        &[
            APPROVAL_REQUEST_PROTOCOL,
            "central-engine-model",
            "central-link-protocol",
            "central-storage",
            "fleet-identity-protocol",
            FLEET_RPC,
            "fleet-runtime-ports",
            "message-board",
            "workspace-ids",
            "workspace-model",
        ],
    ),
];
pub(super) const APPROVALS_LAYER: (&str, &[&str]) = (
    "fleet-approvals",
    &[
        APPROVAL_REQUEST_PROTOCOL,
        "central-engine-model",
        "central-storage",
        "fleet-actor-identity",
        FLEET_ENGINE,
        "fleet-identity-protocol",
        "fleet-machine-login",
        "fleet-signin",
        REQUEST_LOG,
        "fleet-runtime-ports",
        LENT_TRANSACTION,
        "workspace-ids",
        // Person approval visibility resolves workspace roles through D123's one resolver.
        "workspace-model",
    ],
);
pub(super) const LENT_TRANSACTION: &str = "fleet-lent-transaction";
const FLEET_RPC: &str = "fleet-rpc";
pub(super) const APPROVAL_REQUEST_PROTOCOL: &str = "approval-request-protocol";
const WORKSPACE_SERVICE: &str = "fleet-workspace-service";
const CENTRAL_CORE: &str = "collaboration-central-core";
const CENTRAL_WORKER: &str = "collaboration-central-cloudflare";
const FLEET_ACCESS: &str = "fleet-workspace-access";
const FLEET_DIRECTORY: &str = "fleet-workspace-directory";
const FLEET_ENGINE: &str = "fleet-engine";
pub(super) const REQUEST_LOG: &str = "fleet-request-log";
const FLEET_MAIL: &str = "fleet-mail";
const FLEET_NOTICES: &str = "fleet-notices";
const FLEET_WAKES: &str = "fleet-wakes";
const FLEET_SCHEDULES: &str = "fleet-schedules";
const FLEET_TIMER_POLICY: &str = "fleet-timer-policy";
pub(super) const HARNESS_CONTRACTS: (&str, &[&str]) = ("switchboard-harness-contracts", &[]);
pub(super) const HARNESS_SHARED_MECHANICS: (&str, &[&str]) = (
    "switchboard-harness-shared-mechanics",
    &[HARNESS_CONTRACTS.0, "state-machine-core"],
);
const HARNESS_LAYERS: [(&str, &[&str]); 2] = [HARNESS_CONTRACTS, HARNESS_SHARED_MECHANICS];
pub(super) const TIMER_CRATES: [(&str, &[&str]); 3] = [
    (
        FLEET_WAKES,
        &[
            "central-engine-model",
            "central-storage",
            "fleet-contracts",
            "fleet-engine",
            // Keep-warm overrides key on the session harness vocabulary and are
            // stored on the organization's lent transaction (wakes/DEL-02).
            "fleet-identity-protocol",
            "fleet-lent-transaction",
            "fleet-runtime-ports",
            "fleet-timer-policy",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        FLEET_SCHEDULES,
        &[
            "central-engine-model",
            "central-storage",
            "fleet-contracts",
            "fleet-engine",
            "fleet-lent-transaction",
            "fleet-runtime-ports",
            "fleet-timer-policy",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (FLEET_TIMER_POLICY, &["central-engine-model"]),
];
pub(super) const MAIL_LAYER: (&str, &[&str]) = (
    FLEET_MAIL,
    &[
        "central-engine-model",
        "central-storage",
        "fleet-contracts",
        LENT_TRANSACTION,
        "fleet-engine",
        "fleet-machine-login",
        "fleet-request-log",
        "fleet-runtime-ports",
        "fleet-workspace-access",
        "workspace-ids",
        "workspace-model",
    ],
);
pub(super) const NOTICES_LAYER: (&str, &[&str]) = (
    FLEET_NOTICES,
    &[
        "central-engine-model",
        "central-storage",
        "fleet-contracts",
        "fleet-engine",
        "fleet-runtime",
        "fleet-runtime-ports",
        "fleet-workspace-access",
        "workspace-ids",
        "workspace-model",
    ],
);
pub(super) const DIRECTORY_LAYER: (&str, &[&str]) = (
    FLEET_DIRECTORY,
    &[
        "central-storage",
        "fleet-contracts",
        "fleet-runtime-ports",
        "message-board",
        "workspace-model",
    ],
);
pub(super) const ENGINE_EDGES: &[&str] = &[
    "central-engine-model",
    "central-storage",
    "fleet-contracts",
    LENT_TRANSACTION,
    "fleet-runtime",
    "fleet-runtime-ports",
    "workspace-model",
];

/// The three types-only session read crates and the one acyclic chain they form:
/// `workspace-ids` <- payloads <- calls <- ports (mac-cutover R43, V12).
pub(super) const SESSION_READ_CRATES: [(&str, &[&str]); 3] = [
    ("switchboard-session-payloads", &["workspace-ids"]),
    (
        "switchboard-session-calls",
        &["workspace-ids", "switchboard-session-payloads"],
    ),
    (
        "switchboard-session-ports",
        &[
            "workspace-ids",
            "switchboard-session-payloads",
            "switchboard-session-calls",
        ],
    ),
];

const APPROVAL_HOLDER: (&str, &[&str]) = (
    "switchboard-approval-holder",
    &[
        "approval-request-protocol",
        "state-machine-core",
        "switchboard-run-gate",
        "workspace-ids",
    ],
);

/// The names of our servers in the programs' settings: data and pure functions.
pub(super) const HARNESS_BASELINE: (&str, &[&str]) = ("switchboard-harness-baseline", &[]);

/// Reads the person's own settings. It knows no account and no Router part.
pub(super) const HARNESS_SETUP: (&str, &[&str]) =
    ("switchboard-harness-setup", &[HARNESS_BASELINE.0]);

const PURE_CRATES: [(&str, &[&str]); 12] = [
    super::session_owner_layers::SESSION_STORE_CONTRACTS,
    ("workspace-ids", &[]),
    (
        "workspace-model",
        &[
            "workspace-ids",
            "agent-automation",
            // The delivery frame reuses the pure session and machine label contracts.
            "collaboration-mail-protocol",
            "message-board",
        ],
    ),
    (
        "central-link-protocol",
        &[
            "approval-request-protocol",
            "fleet-identity-protocol",
            "fleet-rpc",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "central-tool-port",
        &["central-link-protocol", "workspace-ids", "workspace-model"],
    ),
    (
        "switchboard-coordination-ports",
        &[
            // The parent-session approval tools return Central's approval replies unchanged.
            "approval-request-protocol",
            "central-link-protocol",
            "central-tool-port",
            "workspace-ids",
            "workspace-model",
        ],
    ),
    (
        "switchboard-workspace-ports",
        &["central-tool-port", "workspace-ids", "workspace-model"],
    ),
    ("central-storage", &[]),
    ("state-machine-core", &[]),
    (
        "central-engine-model",
        &["central-storage", "state-machine-core"],
    ),
    (
        "workspace-rules",
        &["workspace-model", "central-storage", "state-machine-core"],
    ),
    ("vendor-protocol", &[]),
];
const PROXY_CRATES: &[&str] = &[
    "codex-router-proxy",
    "codex-router-state",
    "codex-router-quota",
    "codex-router-selection",
    "codex-router-auth",
    "codex-router-quota-service",
];
#[path = "workspace_boundary_checks.rs"]
mod checks;
use checks::check_job_reachability;
pub(super) use checks::{
    check_boundaries, check_declared_session_owner_edges, check_declared_session_read_edges,
    check_harness_layers, is_effectful,
};

const ACCOUNT_LAYERS: [(&str, &[&str]); 2] = [HARNESS_BASELINE, HARNESS_SETUP];

#[test]
fn shipping_trees_exclude_custody_test_features() {
    for package in ["codex-router-cli", "agent-collaboration"] {
        for target in ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"] {
            let tree = production_tree(package, target);
            for line in tree.lines() {
                let name = line.split_whitespace().next().unwrap();
                let features = line.split('|').nth(1).unwrap();
                assert!(
                    !features
                        .split(',')
                        .any(|f| matches!(f, "test-support" | "keychain-test-guard"))
                        && !name.ends_with("-test-support"),
                    "{package} {target}: {line}"
                );
            }
        }
    }
}

#[cfg(test)]
fn production_tree(package: &str, target: &str) -> String {
    let output = std::process::Command::new(env!("CARGO"))
        .args([
            "tree",
            "--locked",
            "--offline",
            "-p",
            package,
            "--target",
            target,
            "-e",
            "normal,build",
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
    let tree = String::from_utf8(output.stdout).unwrap();
    assert_eq!(tree.split_whitespace().next(), Some(package));
    tree
}

#[test]
fn account_layers_never_reach_the_proxy() {
    for (root, _) in ACCOUNT_LAYERS {
        for kind in [DependencyKind::Normal, DependencyKind::Build] {
            let err = check_boundaries(&graph(&[(root, "codex-router-proxy", kind)])).unwrap_err();
            assert!(err.to_string().contains("codex-router-proxy"), "{err}");
        }
    }
}

#[test]
fn pure_package_tree_rejects_effectful_transitive_dependencies() {
    assert!(
        check_package_tree_output(
            "workspace-rules v1\nserde v1\ntokio v1",
            &[],
            "workspace-rules"
        )
        .is_err()
    );
    assert!(
        check_package_tree_output("workspace-rules v1\nsqlx-sqlite v1", &[], "workspace-rules")
            .is_err()
    );
    assert!(
        check_package_tree_output(
            "workspace-rules v1\nworkspace-model v1\nuuid v1\nserde v1",
            &[],
            "workspace-rules",
        )
        .is_ok()
    );
}

#[test]
fn access_dependency_tree_allows_tokio_sync_but_rejects_the_executor() {
    let valid = "fleet-workspace-access v1\t\ntokio v1\tsync";
    assert!(check_package_tree_output(valid, &[], FLEET_ACCESS).is_ok());

    let invalid = "fleet-workspace-access v1\t\ntokio v1\trt,sync";
    let violation = check_package_tree_output(invalid, &[], FLEET_ACCESS)
        .expect_err("workspace access cannot enable the Tokio executor");
    assert_eq!(
        violation.to_string(),
        "BD2: fleet-workspace-access reaches Tokio features rt,sync; only sync is allowed"
    );
}

#[test]
fn fleet_package_tree_rejects_an_indirect_wasm_worker_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wasm-worker-dependency");
    for package in ["fleet-contracts", "fleet-runtime-ports", FLEET_ACCESS] {
        check_package_tree(&root, package, None).expect("the native dependency tree is pure");

        let violation = check_package_targets(&root, package)
            .expect_err("the Fleet package must reject the indirect wasm-only Worker dependency");

        assert_eq!(
            violation.to_string(),
            format!(
                "{package} dependency tree for wasm32-unknown-unknown: BD2: pure rules transitively reach worker"
            )
        );
    }
}

#[test]
fn mail_contract_dependency_keeps_model_and_link_transitively_driver_free() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        assert!(check_boundaries(&graph(&[("workspace-model", "agent-automation", kind)])).is_ok());
        assert!(
            check_boundaries(&graph(&[
                ("workspace-model", "collaboration-mail-protocol", kind),
                ("workspace-model", "message-board", kind),
            ]))
            .is_ok()
        );
        assert!(
            check_boundaries(&graph(&[
                ("workspace-model", "agent-automation", kind),
                ("agent-automation", "tokio", kind),
            ]))
            .is_err()
        );
        assert!(
            check_boundaries(&graph(&[
                ("central-link-protocol", "workspace-model", kind),
                ("workspace-model", "agent-automation", kind),
                ("agent-automation", "sqlx-sqlite", kind),
            ]))
            .is_err()
        );
        assert!(check_boundaries(&graph(&[("workspace-model", "unlisted-host", kind)])).is_err());
    }
}

#[test]
fn central_owners_reject_direct_legacy_protocol_edges() {
    for owner in [
        "collaboration-central-core",
        "collaboration-central-cloudflare",
        "collaboration-central-tokio",
    ] {
        for kind in [DependencyKind::Normal, DependencyKind::Build] {
            assert!(check_boundaries(&graph(&[(owner, "collaboration-protocol", kind)])).is_err());
        }
        assert!(
            check_boundaries(&graph(&[(
                owner,
                "collaboration-protocol",
                DependencyKind::Dev
            )]))
            .is_ok()
        );
    }
}

#[test]
fn fleet_interfaces_reject_upward_normal_and_build_edges() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        assert!(
            check_boundaries(&graph(&[("fleet-contracts", "fleet-runtime-ports", kind)])).is_ok()
        );
    }
    for interface in ["fleet-runtime-ports", "fleet-contracts"] {
        for owner in [
            "collaboration-central-core",
            "collaboration-central-tokio",
            "collaboration-central-cloudflare",
        ] {
            for kind in [DependencyKind::Normal, DependencyKind::Build] {
                let violation = check_boundaries(&graph(&[(interface, owner, kind)]))
                    .expect_err("the Fleet interface must reject an upward edge");
                assert_eq!(
                    violation.to_string(),
                    format!("BD1: forbidden {kind:?} dependency {interface} -> {owner}")
                );
            }
        }
    }
}

#[test]
fn workspace_rpc_rejects_upward_normal_and_build_edges() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        for (from, to) in [
            (FLEET_RPC, "fleet-runtime"),
            (WORKSPACE_SERVICE, CENTRAL_WORKER),
            (WORKSPACE_SERVICE, CENTRAL_CORE),
            (WORKSPACE_SERVICE, "fleet-runtime"),
            (CENTRAL_CORE, WORKSPACE_SERVICE),
        ] {
            let violation = check_boundaries(&graph(&[(from, to, kind)]))
                .expect_err("the workspace RPC layer must reject an upward edge");
            let diagnostic = violation.to_string();
            assert!(
                diagnostic.contains(from) && diagnostic.contains(to),
                "{diagnostic}"
            );
        }
    }
}

#[test]
fn workspace_rpc_rejects_effects_and_concrete_sqlite_in_the_package_tree() {
    for (package, allowed, dependency) in [
        (FLEET_RPC, &[][..], "sqlx"),
        (FLEET_RPC, &[][..], "worker"),
        (WORKSPACE_SERVICE, SERVICE_SUPPORT_PACKAGES, "sqlx-sqlite"),
        (WORKSPACE_SERVICE, SERVICE_SUPPORT_PACKAGES, "tokio"),
        (CENTRAL_WORKER, &[][..], "libsqlite3-sys"),
    ] {
        let violation =
            check_package_tree_output(&format!("{package} v1\n{dependency} v1"), allowed, package)
                .expect_err("the workspace RPC layer must reject this dependency");
        assert!(violation.to_string().contains(dependency));
    }
}

fn graph(edges: &[(&str, &str, DependencyKind)]) -> NonDevDependencyGraph {
    let names: BTreeMap<_, _> = edges
        .iter()
        .flat_map(|(from, to, _)| [*from, *to])
        .map(|name| (name.to_owned(), name.to_owned()))
        .collect();
    let mut graph = NonDevDependencyGraph {
        workspace_members: names
            .keys()
            .filter(|name| !matches!(name.as_str(), "tokio" | "sqlx" | "sqlx-sqlite"))
            .cloned()
            .collect(),
        names,
        edges: BTreeMap::new(),
        dev_edges: BTreeMap::new(),
    };
    for (from, to, kind) in edges {
        match kind {
            DependencyKind::Dev => {
                graph
                    .dev_edges
                    .entry((*from).to_owned())
                    .or_default()
                    .insert((*to).to_owned());
            }
            DependencyKind::Normal | DependencyKind::Build => {
                graph
                    .edges
                    .entry((*from).to_owned())
                    .or_default()
                    .insert(((*to).to_owned(), *kind));
            }
        }
    }
    graph
}
#[test]
fn lent_transaction_allows_sqlx_without_a_backend() {
    let neutral = "fleet-lent-transaction v1\nsqlx v0.9\nsqlx-core v0.9";
    assert!(check_package_tree_output(neutral, &[], LENT_TRANSACTION).is_ok());
    for backend in [
        "sqlx-sqlite",
        "sqlx-postgres",
        "sqlx-mysql",
        "sqlx-durable-object",
    ] {
        let with_backend = format!("{neutral}\n{backend} v0.9");
        assert!(check_package_tree_output(&with_backend, &[], LENT_TRANSACTION).is_err());
    }
}

#[test]
fn session_store_contracts_reject_storage_and_runtime_edges() {
    let contracts = "switchboard-session-store-contracts";
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        assert!(
            check_boundaries(&graph(&[
                (contracts, "collaboration-protocol", kind),
                (contracts, "workspace-ids", kind)
            ]))
            .is_ok()
        );
        let violation = check_boundaries(&graph(&[(contracts, "switchboard-session-store", kind)]))
            .expect_err("contracts cannot depend on their implementation");
        assert_eq!(
            violation.to_string(),
            format!("BD1: forbidden {kind:?} dependency {contracts} -> switchboard-session-store")
        );
        for effect in ["sqlx", "tokio"] {
            let violation = check_boundaries(&graph(&[(contracts, effect, kind)]))
                .expect_err("contracts must stay pure");
            assert_eq!(
                violation.to_string(),
                format!("BD2: {contracts} depends on effectful package {effect}")
            );
        }
    }
}

#[test]
fn pure_rules_reject_unlisted_workspace_and_transitive_external_effects() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        assert!(check_boundaries(&graph(&[("workspace-rules", "unlisted-host", kind)])).is_err());
        assert!(
            check_boundaries(&graph(&[
                ("workspace-rules", "workspace-model", kind),
                ("workspace-model", "tokio", kind)
            ]))
            .is_err()
        );
        assert!(check_boundaries(&graph(&[("workspace-rules", "sqlx-sqlite", kind)])).is_err());
        assert!(
            check_boundaries(&graph(&[("fleet-runtime-ports", LENT_TRANSACTION, kind)])).is_err()
        );
    }
    assert!(
        check_boundaries(&graph(&[
            ("workspace-rules", "workspace-model", DependencyKind::Normal),
            ("workspace-model", "workspace-ids", DependencyKind::Build)
        ]))
        .is_ok()
    );
}
#[test]
fn proxy_boundary_rejects_direct_and_transitive_normal_and_build_edges() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        assert!(
            check_boundaries(&graph(&[(
                "codex-router-proxy",
                "collaboration-runtime",
                kind
            )]))
            .is_err()
        );
        assert!(
            check_boundaries(&graph(&[
                ("codex-router-auth", "unlisted-middle", kind),
                ("unlisted-middle", "message-board", kind)
            ]))
            .is_err()
        );
    }
    assert!(
        check_boundaries(&graph(&[(
            "codex-router-host",
            "collaboration-runtime",
            DependencyKind::Normal
        )]))
        .is_ok()
    );
    assert!(
        check_boundaries(&graph(&[(
            "codex-router-proxy",
            "collaboration-runtime",
            DependencyKind::Dev
        )]))
        .is_ok()
    );
}

#[cfg(test)]
#[path = "approval_holder_dependency_test.rs"]
mod approval_holder_dependency_tests;

#[cfg(test)]
#[path = "session_read_dependency_test.rs"]
mod session_read_dependency_tests;

#[cfg(test)]
#[path = "session_read_policy.rs"]
mod session_read_policy;

#[test]
fn event_readers_cannot_reach_either_store_through_a_normal_or_build_dependency() {
    for (owner, _) in [
        SESSION_EVENTS,
        SESSION_READ_SERVICE,
        SESSION_COMMAND_SERVICE,
    ] {
        for store in [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0] {
            for kind in [DependencyKind::Normal, DependencyKind::Build] {
                for edges in [
                    vec![(owner, store, kind)],
                    vec![
                        (owner, "neutral-crate", kind),
                        ("neutral-crate", store, DependencyKind::Normal),
                    ],
                ] {
                    let violation = check_boundaries(&graph(&edges)).unwrap_err();
                    assert_eq!(
                        violation.to_string(),
                        format!("DEL-10: {owner} reaches {store}")
                    );
                }
            }
        }
    }
}

#[test]
fn events_dev_edges_refuse_storage_but_allow_log_inspection() {
    for store in [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0] {
        let violation = check_boundaries(&graph(&[(SESSION_EVENTS.0, store, DependencyKind::Dev)]))
            .unwrap_err();
        assert_eq!(
            violation.to_string(),
            format!(
                "BD1: forbidden Dev dependency {} -> {store}",
                SESSION_EVENTS.0
            )
        );
    }
    check_boundaries(&graph(&[(SESSION_EVENTS.0, "sqlx", DependencyKind::Dev)])).unwrap();
}

#[test]
fn event_package_tree_requires_its_root_and_rejects_store_even_below_test_support() {
    let check = |tree: &str| check_package_tree_output(tree, &[], SESSION_EVENTS.0);
    assert!(check("").is_err());
    assert!(check("sqlx v1\nswitchboard-session-events v1").is_err());
    let clean = "switchboard-session-events v1\t\t\ncodex-router-test-support v1\t\t\nsqlx v1\t\t\nswitchboard-session-store-other v1";
    check(clean).unwrap();
    for name in [SESSION_STORE.0, SESSION_STORE_CONTRACTS.0] {
        let error = check(&format!("{clean}\n{name} v1\t\t (*)")).unwrap_err();
        assert!(error.to_string().contains(name));
    }
}
