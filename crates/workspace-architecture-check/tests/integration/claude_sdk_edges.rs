use super::{DependencyKind, NonDevDependencyGraph};
use std::collections::BTreeMap;
fn edge(target: &str, kind: DependencyKind) -> NonDevDependencyGraph {
    let mut graph = NonDevDependencyGraph {
        names: BTreeMap::from([
            ("provider".into(), "claude-sdk-harness".into()),
            ("target".into(), target.into()),
        ]),
        edges: BTreeMap::from([("provider".into(), [("target".into(), kind)].into())]),
        dev_edges: BTreeMap::new(),
        workspace_members: ["provider".into()].into(),
    };
    if target != "sqlx" {
        graph.workspace_members.insert("target".into());
    }
    graph
}
#[test]
fn native_claude_only_uses_the_harness_contract_and_neutral_ports() {
    for kind in [DependencyKind::Normal, DependencyKind::Build] {
        for target in [
            "acp-client-runtime",
            "switchboard-harness-controller",
            "codex-router-host",
            "claude-account-adapter",
            "sqlx",
        ] {
            let error = edge(target, kind).check_policy().unwrap_err();
            assert_eq!(error.source_name, "claude-sdk-harness");
            assert_eq!(error.destination_name, target);
            assert_eq!(error.kind, kind);
        }
        edge("switchboard-harness-contracts", kind)
            .check_policy()
            .unwrap();
    }
}
