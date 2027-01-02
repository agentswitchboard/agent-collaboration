use std::{fs, os::unix::process::CommandExt, process::Command};

#[test]
fn debug_signing_precedes_version_output() {
    if std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true") {
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    for executable in [
        env!("CARGO_BIN_EXE_agent-collaboration"),
        env!("CARGO_BIN_EXE_agent-sessions"),
    ] {
        let name = std::path::Path::new(executable).file_name().unwrap();
        let copy = directory.path().join(name);
        fs::copy(executable, &copy).unwrap();
        let wrong = directory.path().join("wrong-id-helper");
        fs::copy(executable, &wrong).unwrap();
        assert!(
            Command::new(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../scripts/cargo_debug_signing_runner.sh"
            ))
            .arg("--sign-only")
            .arg(&copy)
            .arg(&wrong)
            .status()
            .unwrap()
            .success()
        );
        let version = |path: &std::path::Path, actions: Option<&str>| {
            let mut command = Command::new(path);
            command
                .arg0(name)
                .arg("--version")
                .env_remove("GITHUB_ACTIONS");
            if let Some(value) = actions {
                command.env("GITHUB_ACTIONS", value);
            }
            command.output().unwrap()
        };
        let signed = version(&copy, None);
        assert_eq!(signed.status.code(), Some(0), "{signed:?}");
        for actions in [None, Some("1")] {
            let refused = version(&wrong, actions);
            assert_eq!(refused.status.code(), Some(2), "{refused:?}");
            assert!(refused.stdout.is_empty());
            let error = String::from_utf8(refused.stderr).unwrap();
            assert!(error.contains("refusing to run unsigned debug"));
            assert!(error.contains("scripts/cargo_debug_signing_runner.sh --sign-only"));
        }
        let ci = version(&wrong, Some("true"));
        assert_eq!(ci.status.code(), Some(0), "{ci:?}");
        assert_eq!(ci.stdout, signed.stdout);
    }
}
