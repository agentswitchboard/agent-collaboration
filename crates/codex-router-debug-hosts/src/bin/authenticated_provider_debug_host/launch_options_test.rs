use super::*;
#[test]
fn exclusive_provider_and_run_directory() {
    let base = ["host", "--run-directory", "/tmp/route-a"];
    assert!(Arguments::try_parse_from(base).is_err());
    let cursor = ["--cursor-acp-executable", "/bin/sh"];
    assert!(Arguments::try_parse_from([base.as_slice(), &cursor].concat()).is_ok());
    for extra in [
        ["--resume-run-directory", "/tmp/old"],
        ["--claude-acp-executable", "/bin/sh"],
    ] {
        assert!(Arguments::try_parse_from([base.as_slice(), &cursor, &extra].concat()).is_err());
    }
}
#[test]
fn admit_directory_must_stay_inside_run_directory() {
    let home = tempfile::tempdir().unwrap();
    let valid = Arguments::try_parse_from([
        "host",
        "--run-directory",
        "/tmp/route-a",
        "--admit-directory",
        "/tmp/route-a/admit",
        "--cursor-acp-executable",
        "/bin/sh",
    ])
    .unwrap()
    .validate(home.path(), None)
    .unwrap();
    let expected = Path::new("/tmp")
        .canonicalize()
        .unwrap()
        .join("route-a/admit");
    assert_eq!(valid.admit_directory, Some(expected));

    for bad in [
        "/tmp/other/admit",
        "/tmp/route-a",
        "/tmp/route-a/../other",
        "admit",
    ] {
        let parsed = Arguments::try_parse_from([
            "host",
            "--run-directory",
            "/tmp/route-a",
            "--admit-directory",
            bad,
            "--cursor-acp-executable",
            "/bin/sh",
        ])
        .unwrap();
        assert!(
            parsed.validate(home.path(), None).is_err(),
            "expected admit directory {bad:?} to be rejected"
        );
    }
}
#[test]
fn protected_ports_and_production_root_are_refused() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join(".codex-router");
    std::fs::create_dir(&root).unwrap();
    for port in [0, 8787, 8788, 19741, 19742, 19743, 43127, 18821] {
        let args = Arguments::try_parse_from([
            "host",
            "--run-directory",
            "/tmp/route-a",
            "--claude-acp-executable",
            "/bin/sh",
            "--router-binary",
            "/bin/sh",
            "--proxy-root",
            root.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .unwrap();
        let error = args
            .validate(home.path(), Some("/bin/sh".into()))
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains(if port == 18821 {
                "separate from normal state"
            } else {
                "protected port"
            }),
            "{error}"
        );
    }
}
