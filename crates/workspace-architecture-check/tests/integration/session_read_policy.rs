//! The session read crates seen from outside: who may mint a verified read principal, and
//! a client crate outside the workspace graph that builds on exactly the three read crates.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// The one constructor of `VerifiedReadPrincipal` (`switchboard-session-ports`).
const MINT_CALL: &str = "mint_verified_principal";

/// The production sources that may make a principal: the defining crate (its mint and its
/// `test-support` fixtures), sign-in, which verifies tickets and local owner proofs, and the
/// Host, which assembles the Router. Dev tests (`tests/`, `*_test.rs`) may use the fixtures.
const MINT_SOURCE_ROOTS: [&str; 3] = [
    "crates/switchboard-session-ports/src/",
    "crates/fleet-signin/src/",
    "crates/codex-router-host/src/",
];

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn is_dev_test_source(relative: &str) -> bool {
    relative.ends_with("_test.rs") || relative.contains("/tests/")
}

/// Refuses any production source outside the allowed roots that names the mint.
fn check_mint_call_sites<'a>(
    sources: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), String> {
    let mut forbidden = sources
        .into_iter()
        .filter(|(relative, text)| {
            text.contains(MINT_CALL)
                && !is_dev_test_source(relative)
                && !MINT_SOURCE_ROOTS
                    .iter()
                    .any(|allowed| relative.starts_with(allowed))
        })
        .map(|(relative, _)| relative.to_owned())
        .collect::<Vec<_>>();
    forbidden.sort();
    if forbidden.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "BD5: only sign-in and the Host may call {MINT_CALL}; found in {}",
            forbidden.join(", ")
        ))
    }
}

fn rust_sources_under(directory: &Path, root: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources_under(&path, root, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            found.push((relative, fs::read_to_string(&path).unwrap()));
        }
    }
}

fn workspace_crate_sources(root: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root.join("crates")).unwrap() {
        let source_directory = entry.unwrap().path().join("src");
        if source_directory.is_dir() {
            rust_sources_under(&source_directory, root, &mut found);
        }
    }
    found
}

#[test]
fn only_sign_in_and_the_host_mint_a_verified_read_principal() {
    let root = fs::canonicalize(workspace_root()).unwrap();
    let sources = workspace_crate_sources(&root);
    assert!(
        sources.iter().any(|(relative, text)| relative
            == "crates/switchboard-session-ports/src/authority_mint.rs"
            && text.contains(&format!("pub fn {MINT_CALL}("))),
        "the scan must see the mint's own definition"
    );
    check_mint_call_sites(
        sources
            .iter()
            .map(|(relative, text)| (relative.as_str(), text.as_str())),
    )
    .unwrap();
}

#[test]
fn a_mint_call_from_the_mcp_server_or_the_read_service_is_refused() {
    let call = "let principal = authority_mint::mint_verified_principal(person, proof)?;";
    for forbidden in [
        "crates/collaboration-mcp/src/mcp_server/session_read_tools.rs",
        "crates/switchboard-session-read-service/src/principal.rs",
    ] {
        assert_eq!(
            check_mint_call_sites([(forbidden, call)]),
            Err(format!(
                "BD5: only sign-in and the Host may call {MINT_CALL}; found in {forbidden}"
            )),
        );
    }
    for allowed in [
        "crates/fleet-signin/src/workspace_capability_ticket.rs",
        "crates/codex-router-host/src/session_read_assembly.rs",
        "crates/switchboard-session-ports/src/test_support.rs",
        "crates/collaboration-mcp/src/mcp_server/session_read_tools_test.rs",
        "crates/switchboard-session-read-service/tests/integration/v27_inspect_and_endings.rs",
    ] {
        assert_eq!(
            check_mint_call_sites([(allowed, call)]),
            Ok(()),
            "{allowed}"
        );
    }
}

/// Stages the consumer fixture with absolute paths and the workspace's own lockfile under
/// the worktree's existing `target/`, so it resolves the pinned versions offline and reuses
/// built dependencies instead of starting a fresh build directory.
fn staged_consumer(root: &Path) -> PathBuf {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/session-read-consumer");
    let staged = root.join("target/session-read-consumer");
    fs::create_dir_all(staged.join("src")).unwrap();
    let manifest = fs::read_to_string(fixture.join("Cargo.toml"))
        .unwrap()
        .replace("../../../../", &format!("{}/crates/", root.display()));
    fs::write(staged.join("Cargo.toml"), manifest).unwrap();
    fs::copy(fixture.join("src/lib.rs"), staged.join("src/lib.rs")).unwrap();
    fs::copy(root.join("Cargo.lock"), staged.join("Cargo.lock")).unwrap();
    staged
}

#[test]
fn an_outside_client_builds_on_exactly_the_three_read_crates_for_the_host_and_wasm() {
    let root = fs::canonicalize(workspace_root()).unwrap();
    let staged = staged_consumer(&root);
    let manifest = staged.join("Cargo.toml");

    let tree = Command::new("cargo")
        .current_dir(&staged)
        .args([
            "tree",
            "--offline",
            "--color",
            "never",
            "-e",
            "normal,build",
        ])
        .args(["--prefix", "none", "--format", "{p}", "--manifest-path"])
        .arg(&manifest)
        .output()
        .unwrap();
    assert!(
        tree.status.success(),
        "{}",
        String::from_utf8_lossy(&tree.stderr)
    );
    let workspace_crates = String::from_utf8(tree.stdout)
        .unwrap()
        .lines()
        .filter(|line| line.contains(&format!("({}/crates/", root.display())))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        workspace_crates,
        [
            "switchboard-session-calls",
            "switchboard-session-payloads",
            "switchboard-session-ports",
            "workspace-ids",
        ]
        .map(str::to_owned)
        .into(),
        "the client reaches the three read crates and the shared identifier crate only"
    );

    for target in [None, Some("wasm32-unknown-unknown")] {
        let mut build = Command::new("cargo");
        build
            .current_dir(&staged)
            .env("CARGO_TARGET_DIR", root.join("target"))
            .args(["build", "--offline", "--color", "never", "--manifest-path"])
            .arg(&manifest);
        if let Some(target) = target {
            build.args(["--target", target]);
        }
        let output = build.output().unwrap();
        assert!(
            output.status.success(),
            "the outside client must build for {}: {}",
            target.unwrap_or("the host"),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
