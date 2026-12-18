use std::process::Command;

#[test]
fn shipping_binaries_never_enable_fixture_broker() {
    for package in ["codex-router-cli", "agent-collaboration"] {
        let output = Command::new(env!("CARGO"))
            .args([
                "tree",
                "--locked",
                "--offline",
                "-p",
                package,
                "-e",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}|{f}",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let tree = String::from_utf8(output.stdout).unwrap();
        assert!(tree.starts_with(&format!("{package} v")));
        if package == "codex-router-cli" {
            assert!(
                tree.lines()
                    .any(|line| line.starts_with("switchboard-router-broker v")),
                "shipping Router must include the broker"
            );
        }
        for line in tree
            .lines()
            .filter(|line| line.starts_with("switchboard-router-broker v"))
        {
            let (_, features) = line.split_once('|').unwrap();
            assert!(
                !features
                    .trim_end_matches(" (*)")
                    .split(',')
                    .any(|name| name == "fixture-broker"),
                "{package} enables {line}"
            );
        }
    }
}
