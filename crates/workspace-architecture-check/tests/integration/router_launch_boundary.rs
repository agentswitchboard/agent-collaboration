//! D136's face launcher is only linked into an integration test executable.
use std::{fs, path::Path, process::Command};

fn production_reference(path: &Path, source: &str) -> Result<(), Box<dyn std::error::Error>> {
    if source.contains("create_from_router_launch") {
        return Err(format!("production launch reference in {}", path.display()).into());
    }
    Ok(())
}

fn check_sources(directory: &Path) -> Result<(), Box<dyn std::error::Error>> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            check_sources(&path)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path)?;
            production_reference(&path, &source)?;
        }
    }
    Ok(())
}

#[test]
fn d136_launcher_stays_in_the_host_integration_target() -> Result<(), Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = fs::read_to_string(
        root.join("crates/codex-router-host/tests/integration/router_launch_faces.rs"),
    )?;
    if !source.contains("fn create_from_router_launch")
        || !source.contains("self.create_from_router_launch(")
    {
        return Err("missing integration launcher or its positive control".into());
    }
    let port = root.join("crates/codex-router-host/src/provider_session_command_port.rs");
    let mut mutated = fs::read_to_string(&port)?;
    mutated.push_str("\nfn create_from_router_launch() {}");
    if production_reference(&port, &mutated).is_ok() {
        return Err("production mutation escaped the guard".into());
    }
    for entry in fs::read_dir(root.join("crates"))? {
        let dir = entry?.path().join("src");
        if dir.is_dir() {
            check_sources(&dir)?;
        }
    }
    for (package, feature) in [
        ("codex-router-debug-hosts", Some("local-central-debug-host")),
        ("codex-router-debug-hosts", Some("preview-host")),
        ("codex-router-cli", None),
        ("agent-collaboration", None),
        ("codex-router-debug-hosts", Some("runtime-test-support")),
        ("codex-router-debug-hosts", Some("signin-test-support")),
    ] {
        let mut tree = Command::new("cargo");
        tree.current_dir(&root).args([
            "tree",
            "--offline",
            "--locked",
            "-p",
            package,
            "-e",
            "normal,build",
            "--format",
            "{p}|{f}",
        ]);
        if let Some(feature) = feature {
            tree.args(["--features", feature]);
        }
        let output = tree.output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        let graph = String::from_utf8(output.stdout)?;
        for line in graph
            .lines()
            .filter(|line| line.contains("codex-router-host v"))
        {
            let (_, features) = line
                .trim_end_matches(" (*)")
                .split_once('|')
                .ok_or("missing feature inventory")?;
            if features.split(',').any(|name| name == "test-support") {
                return Err(format!("{package} {feature:?} contains {line}").into());
            }
        }
    }
    Ok(())
}
