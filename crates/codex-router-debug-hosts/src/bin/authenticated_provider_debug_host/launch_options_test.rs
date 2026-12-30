use super::*;
#[test]
fn multiple_providers_and_exclusive_run_directory() {
    let base = ["host", "--run-directory", "/tmp/route-a"];
    assert!(Arguments::try_parse_from(base).is_err());
    let cursor = ["--cursor-acp-executable", "/bin/sh"];
    assert!(Arguments::try_parse_from([base.as_slice(), &cursor].concat()).is_ok());
    assert!(
        Arguments::try_parse_from(
            [
                base.as_slice(),
                &cursor,
                &["--resume-run-directory", "/tmp/old"]
            ]
            .concat()
        )
        .is_err()
    );
    let options = Arguments::try_parse_from(
        [
            base.as_slice(),
            &cursor,
            &[
                "--claude-sdk-path",
                "/opt/Claude SDK/sdk.mjs",
                "--antigravity-acp-executable",
                "/bin/sh",
                "--codex-executable",
                "/bin/sh",
            ],
        ]
        .concat(),
    )
    .unwrap()
    .validate(Path::new("/tmp"), None)
    .unwrap();
    assert_eq!(options.harness(), "claude");
    assert!(
        options.proxy.is_none()
            && options.cursor.is_some()
            && options.antigravity.is_some()
            && options.codex_executable.is_some()
    );
    let binding = options.claude.unwrap().claude_binding().unwrap();
    assert!(binding.launch.arguments.is_empty());
    assert_eq!(
        binding.launch.environment,
        [(
            "SWITCHBOARD_CLAUDE_SDK_PATH".to_owned(),
            "/opt/Claude SDK/sdk.mjs".to_owned()
        )]
    );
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
            "--claude-sdk-path",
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
