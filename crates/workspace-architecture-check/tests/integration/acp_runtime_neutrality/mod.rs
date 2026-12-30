//! R43 / V10. Provider-specific wire formats belong to the adapters.
use std::{fs, path::Path};

fn names_agent(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    if lower
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|token| token == "agy")
    {
        return true;
    }
    if [
        "claude",
        "antigravity",
        "create_plan",
        "update_todos",
        "_auth/status_update",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        return true;
    }
    // Remove only buffer, pagination and quota expressions. Keep checking
    // the rest of the line, including comments and string literals.
    let mut remaining = line.to_owned();
    for allowed in [
        "io::Cursor::",
        "next_cursor",
        "seen_cursors",
        "turn.cursor",
        "turn_local_cursors",
        "own_turn_cursors",
        "let mut cursor ",
        ".cursor(cursor.clone())",
        "self.cursor =",
        "cursor = Some(",
        "cursor: Option<i64>",
        "cursor: None",
    ] {
        remaining = remaining.replace(allowed, "");
    }
    remaining.to_ascii_lowercase().contains("cursor")
}

fn inspect_sources(directory: &Path, violations: &mut Vec<String>) -> std::io::Result<usize> {
    let mut count = 0;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            count += inspect_sources(&path, violations)?;
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".rs") || name.ends_with("_test.rs") || name.ends_with("_tests.rs") {
            continue;
        }
        count += 1;
        for (index, line) in fs::read_to_string(&path)?.lines().enumerate() {
            if names_agent(line) {
                violations.push(format!("{}:{}: {line}", path.display(), index + 1));
            }
        }
    }
    Ok(count)
}

#[test]
fn acp_runtime_accepts_agent_rules_only_by_parameter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../acp-client-runtime/src");
    let mut violations = Vec::new();
    assert!(inspect_sources(&root, &mut violations).expect("read all runtime sources") > 0);
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn detector_distinguishes_agents_from_pagination_and_buffers() {
    for forbidden in [
        "cursor/ask_question",
        "ClaudeSettingsRule",
        "Antigravity",
        "agy",
        "AGY_PROFILE",
        "run agy acp",
        "cursor/create_plan",
        "next_cursor // CursorAcpBehavior",
        "UPDATE_TODOS",
        "_auth/status_update",
    ] {
        assert!(names_agent(forbidden), "{forbidden}");
    }
    for allowed in [
        "next_cursor",
        "strategy",
        "legacy",
        "io::Cursor::new",
        "turn.cursor",
        "seen_cursors",
    ] {
        assert!(!names_agent(allowed), "{allowed}");
    }
}
