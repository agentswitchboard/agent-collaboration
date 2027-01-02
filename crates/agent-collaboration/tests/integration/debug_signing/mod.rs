use std::{fs, process::Command};

#[test]
fn debug_signing_precedes_version_output() {
    let directory = tempfile::tempdir().unwrap();
    for executable in [
        env!("CARGO_BIN_EXE_agent-collaboration"),
        env!("CARGO_BIN_EXE_agent-sessions"),
    ] {
        let name = std::path::Path::new(executable).file_name().unwrap();
        let copy = directory.path().join(name);
        fs::copy(executable, &copy).unwrap();
        assert!(
            Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&copy)
                .status()
                .unwrap()
                .success()
        );
        let version = |path: &std::path::Path| {
            Command::new(path)
                .arg("--version")
                .env_remove("GITHUB_ACTIONS")
                .output()
                .unwrap()
        };
        let refused = version(&copy);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let error = String::from_utf8(refused.stderr).unwrap();
        assert!(error.contains("refusing to run unsigned debug"));
        assert!(error.contains("scripts/cargo_debug_signing_runner.sh --sign-only"));
        let ci = Command::new(&copy)
            .env("GITHUB_ACTIONS", "true")
            .arg("--version")
            .output()
            .unwrap();
        assert_eq!(ci.status.code(), Some(0), "{ci:?}");
        if std::env::var_os("GITHUB_ACTIONS").is_some_and(|value| value == "true") {
            continue;
        }
        let wrong = directory.path().join("wrong-id-helper");
        fs::copy(&copy, &wrong).unwrap();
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
        let signed = version(&copy);
        assert_eq!(signed.status.code(), Some(0), "{signed:?}");
        let mismatch = version(&wrong);
        assert_eq!(mismatch.status.code(), Some(2), "{mismatch:?}");
        assert!(
            String::from_utf8_lossy(&mismatch.stderr).contains("refusing to run unsigned debug")
        );
    }
}
