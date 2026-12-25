//! R43. Provider names and extension methods belong to adapters.
use super::{NonDevDependencyGraph, read_metadata};
use std::{collections::BTreeSet, fs, path::Path};

fn forbidden(file: &str, line: &str) -> bool {
    // Only the exact SDK pagination, quota DB positions and projection reset are cursors.
    let allowed: &[&str] = match file {
        "agent_session_client/provider_lifecycle_requests.rs" => &[
            "let mut cursor = None::<String>;",
            "let mut seen_cursors = BTreeSet::new();",
            ".cursor(cursor.clone());",
            "let Some(next_cursor) = response.next_cursor else {",
            "if !seen_cursors.insert(next_cursor.clone()) || seen_cursors.len() > 128 {",
            "cursor = Some(next_cursor);",
        ],
        "owner_wire/turn_quota.rs" => &[
            "cursor: Option<i64>,",
            "pub(super) cursor: Option<i64>,",
            "cursor: None,",
            "self.cursor = self.inspector.capture(&self.session).await;",
        ],
        "owner_wire/prompt_terminal.rs" => &[".inspect(&turn.session, turn.cursor, &response)"],
        "provider_item_projection.rs" => &["pub(crate) fn discard_turn_local_cursors(&mut self) {"],
        "owner_wire/owner_session_stream.rs" => &["projection.discard_turn_local_cursors();"],
        _ => &[],
    };
    let lower = line.to_ascii_lowercase();
    !allowed.contains(&line.trim())
        && [
            "claude",
            "cursor",
            "antigravity",
            "_auth/status_update",
            "cursor/ask_question",
            "cursor/create_plan",
            "cursor/update_todos",
            "cursor/list_available_models",
            "cursor_login",
        ]
        .iter()
        .any(|name| lower.contains(name))
}

fn inspect(root: &Path, dir: &Path, violations: &mut Vec<String>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if !path.ends_with("test_support") {
                inspect(root, &path, violations)?;
            }
            continue;
        }
        let file = path
            .strip_prefix(root)
            .map_err(std::io::Error::other)?
            .to_string_lossy();
        if !file.ends_with(".rs") || file.ends_with("_test.rs") || file.ends_with("_tests.rs") {
            continue;
        }
        let mut cfg_test = false;
        let mut test_indent = None;
        for (index, line) in fs::read_to_string(&path)?.lines().enumerate() {
            if let Some(indent) = test_indent {
                if line.trim() == "}" && line.len() == indent + 1 {
                    test_indent = None;
                }
                continue;
            }
            if cfg_test && line.trim() == "mod tests {" {
                test_indent = Some(line.len() - line.trim_start().len());
                cfg_test = false;
                continue;
            }
            cfg_test = line.trim() == "#[cfg(test)]";
            if forbidden(&file, line) {
                violations.push(format!("{file}:{}: {line}", index + 1));
            }
        }
    }
    Ok(())
}

#[test]
fn production_names_no_agent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../acp-client-runtime/src");
    let mut violations = Vec::new();
    inspect(&root, &root, &mut violations).expect("read ACP sources");
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn rejects_agent_names_in_identifiers_comments_and_strings() {
    for source in [
        "struct CursorQuestion;",
        "fn claudeCode() {}",
        "// Antigravity",
        "\"_auth/status_update\"",
        "cursor/ask_question",
        "CURSOR/CREATE_PLAN",
        "cursor/update_todos",
        "cursor/list_available_models",
        "cursor_login",
        "// cursor: Option<i64>,",
    ] {
        assert!(forbidden("owner_wire/turn_quota.rs", source), "{source}");
    }
    assert!(!forbidden(
        "owner_wire/turn_quota.rs",
        "cursor: Option<i64>,"
    ));
    assert!(forbidden("other.rs", "cursor: Option<i64>,"));
}

fn package_tree_has_adapter(
    root: &Path,
    name: &str,
    args: &[&str],
) -> Result<bool, Box<dyn std::error::Error>> {
    let output = std::process::Command::new("cargo")
        .current_dir(root)
        .args([
            "tree",
            "--locked",
            "--offline",
            "-p",
            name,
            "-e",
            "normal,build,dev",
            "--target",
            "all",
            "--prefix",
            "none",
        ])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "{name} {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    let tree = String::from_utf8(output.stdout)?;
    let mut packages = tree
        .lines()
        .filter_map(|line| line.split_whitespace().next());
    if packages.next() != Some(name) {
        return Err(format!("missing package root {name}").into());
    }
    Ok(packages.any(|pkg| pkg == "acp-provider-adapters"))
}

#[test]
fn independent_acp_test_tree_excludes_adapters_and_host_control_finds_them() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for args in [&[][..], &["--all-features"][..]] {
        assert!(
            package_tree_has_adapter(&root, "codex-router-host", args).expect("Host control tree")
        );
        assert!(
            !package_tree_has_adapter(&root, "acp-client-runtime", args).expect("ACP package tree")
        );
    }
}

#[test]
fn no_shipping_path_to_adapters() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for args in [&[][..], &["--all-features"][..]] {
        let graph = NonDevDependencyGraph::from_metadata(
            read_metadata(&root, args).expect("resolved metadata"),
        );
        let target = graph
            .workspace_id("acp-provider-adapters")
            .expect("adapters");
        let mut pending = vec![graph.workspace_id("acp-client-runtime").expect("runtime")];
        let mut seen = BTreeSet::new();
        while let Some(current) = pending.pop() {
            if seen.insert(current) {
                for (dep, kind) in graph.edges.get(current).into_iter().flatten() {
                    assert_ne!(
                        dep, target,
                        "{args:?}: reachable through {current} via {kind:?}"
                    );
                    pending.push(dep.as_str());
                }
            }
        }
    }
}
