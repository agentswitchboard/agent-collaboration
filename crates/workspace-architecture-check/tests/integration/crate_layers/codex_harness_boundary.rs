//! All features unify the vendor codecs, so the source boundary matters too.
use std::{fs, path::Path};

fn inspect_sources(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            inspect_sources(&path)?;
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path)?;
            let compact: String = source.split_whitespace().collect();
            for forbidden in [
                "vendor_protocol::acp",
                "agent_client_protocol",
                "acp_client_runtime",
                "codex_router_host",
                "switchboard_harness_controller",
            ] {
                if compact.contains(forbidden) {
                    return Err(std::io::Error::other(format!(
                        "{} imports {forbidden}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn codex_harness_is_independent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let meta = super::read_metadata(&root, &["--all-features"]).unwrap();
    for package in &meta.packages {
        if !meta.workspace_members.contains(&package.id) {
            continue;
        }
        for dep in &package.dependencies {
            assert!(
                !matches!(
                    dep.name.as_str(),
                    "codex-app-server-protocol"
                        | "codex-protocol"
                        | "codex-core"
                        | "codex-common"
                        | "codex-cli"
                        | "codex-exec"
                ) && !dep.name.starts_with("codex-rs-"),
                "{} declares upstream {}",
                package.name,
                dep.name
            );
            if package.name == "codex-app-server-harness" {
                assert!(
                    !dep.name.starts_with("acp-")
                        && !dep.name.starts_with("agent-client-protocol")
                        && !matches!(
                            dep.name.as_str(),
                            "claude-sdk-harness"
                                | "codex-acp-adapter"
                                | "codex-native-integration"
                                | "switchboard-harness-controller"
                                | "switchboard-session-store-contracts"
                                | "codex-router-host"
                        )
                );
            }
        }
    }
    inspect_sources(&root.join("crates/codex-app-server-harness/src")).unwrap();
}
