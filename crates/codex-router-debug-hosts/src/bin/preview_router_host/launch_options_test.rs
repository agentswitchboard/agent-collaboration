use super::*;
use std::os::unix::fs::{PermissionsExt as _, symlink};

/// One account home and one valid preview Mac beside it.
pub(crate) struct Fixture {
    folder: tempfile::TempDir,
    inherited: InheritedEnvironment,
}

fn private_folder(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        for name in ["root", "home", "codex", "app"] {
            private_folder(&root.join(name));
        }
        for name in PROTECTED_FOLDERS {
            private_folder(&root.join("account").join(name));
        }
        std::fs::write(root.join("codex-router"), b"build").unwrap();
        Self {
            inherited: InheritedEnvironment {
                home: Some(root.join("home").into()),
                codex_home: Some(root.join("codex").into()),
                antigravity_file_tokens: Some("1".into()),
                account_home: root.join("account"),
                user_id: nix::unistd::geteuid().as_raw(),
            },
            folder,
        }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.folder.path().canonicalize().unwrap().join(name)
    }

    /// The valid command line with one flag replaced.
    fn validate(&self, replaced: Option<(&str, &str)>) -> PreviewResult<PreviewLaunch> {
        self.parse_launch(replaced, false)
    }

    fn parse_launch(
        &self,
        replaced: Option<(&str, &str)>,
        resume: bool,
    ) -> PreviewResult<PreviewLaunch> {
        self.launch_with(replaced, resume, &[])
    }

    pub(crate) fn launch_with(
        &self,
        replaced: Option<(&str, &str)>,
        resume: bool,
        extra: &[&str],
    ) -> PreviewResult<PreviewLaunch> {
        let paths = |name: &str| self.path(name).to_str().unwrap().to_owned();
        let mut line = vec!["preview-router-host".to_owned()];
        for (flag, value) in [
            ("--router-root", paths("root")),
            ("--real-owner-home", paths("account")),
            ("--router-binary", paths("codex-router")),
            ("--codex-home", paths("codex")),
            ("--app-server-socket", paths("app/a.sock")),
            ("--port", "45001".to_owned()),
            ("--mcp-bind", "127.0.0.1:45002".to_owned()),
            ("--sign-in-origin", "http://127.0.0.1:45003".to_owned()),
            ("--central-link-origin", "ws://127.0.0.1:45004".to_owned()),
            (
                "--organization-id",
                "019f0000-0000-7000-8000-000000000001".to_owned(),
            ),
            ("--machine-label", "Preview Mac A".to_owned()),
        ] {
            let value = match replaced {
                Some((name, other)) if name == flag => other.to_owned(),
                _ => value,
            };
            line.extend([flag.to_owned(), value]);
        }
        if resume {
            line.push("--resume".to_owned());
        }
        line.extend(extra.iter().map(|arg| (*arg).to_owned()));
        Arguments::try_parse_from(line)?.validate(&self.inherited)
    }

    fn refusal(&self, flag: &str, value: &str) -> String {
        self.validate(Some((flag, value))).unwrap_err().to_string()
    }
}

#[test]
fn resume_is_explicit_and_keeps_the_port_guard() {
    let fixture = Fixture::new();
    assert!(!fixture.validate(None).unwrap().resume);
    assert!(fixture.parse_launch(None, true).unwrap().resume);
    assert!(
        fixture
            .parse_launch(Some(("--port", "19742")), true)
            .is_err()
    );
}

#[test]
fn a_dedicated_loopback_mac_is_accepted() {
    let fixture = Fixture::new();
    let launch = fixture.validate(None).unwrap();
    assert_eq!(launch.port, 45001);
    assert_eq!(launch.home, fixture.path("home"));
    assert_eq!(launch.sign_in_origin.as_str(), "http://127.0.0.1:45003/");
}

#[test]
fn production_ports_are_refused_for_both_listeners() {
    let fixture = Fixture::new();
    for port in PROTECTED_PORTS.into_iter().chain([0]) {
        assert!(
            fixture
                .refusal("--port", &port.to_string())
                .contains("not available"),
            "proxy {port}"
        );
        assert!(
            fixture
                .refusal("--mcp-bind", &format!("127.0.0.1:{port}"))
                .contains("not available"),
            "MCP {port}"
        );
    }
    assert!(
        fixture
            .refusal("--mcp-bind", "127.0.0.1:45001")
            .contains("two ports")
    );
    assert!(
        fixture
            .refusal("--mcp-bind", "0.0.0.0:45002")
            .contains("127.0.0.1")
    );
}

#[test]
fn the_owners_folders_are_refused_directly_through_a_link_and_as_a_parent() {
    let fixture = Fixture::new();
    let link = fixture.path("innocent");
    for name in PROTECTED_FOLDERS {
        let owned = fixture.path("account").join(name);
        let _previous = std::fs::remove_file(&link);
        symlink(&owned, &link).unwrap();
        for path in [
            &owned,
            &owned.join("inside"),
            &link,
            &fixture.path("account"),
        ] {
            for flag in ["--router-root", "--codex-home"] {
                let refusal = fixture.refusal(flag, path.to_str().unwrap());
                assert!(refusal.contains("dedicated"), "{flag} {path:?}: {refusal}");
            }
        }
    }
}

#[test]
fn an_isolated_home_and_file_tokens_are_required() {
    let mut fixture = Fixture::new();
    fixture.inherited.home = Some(fixture.path("account").into());
    assert!(fixture.validate(None).is_err(), "the owner's home");
    fixture.inherited.home = Some(fixture.path("home").into());
    for missing in [None, Some("0".into())] {
        fixture.inherited.antigravity_file_tokens = missing;
        let refusal = fixture.validate(None).unwrap_err().to_string();
        assert!(refusal.contains("login Keychain"), "{refusal}");
    }
    fixture.inherited.antigravity_file_tokens = Some("1".into());
    fixture.inherited.codex_home = None;
    assert!(fixture.validate(None).is_err(), "agents would use ~/.codex");
}

#[test]
fn a_home_inside_the_router_root_is_refused() {
    let mut fixture = Fixture::new();
    std::fs::write(fixture.path(STATE_SENTINEL), b"preview").unwrap();
    let inside = fixture.path("root").join("home");
    private_folder(&inside);
    fixture.inherited.home = Some(inside.into());
    let refusal = fixture.validate(None).unwrap_err().to_string();
    assert!(refusal.contains("beside --router-root"), "{refusal}");
}

#[test]
fn the_real_home_comes_from_the_password_database() {
    let fixture = Fixture::new();
    let claimed = fixture.path("home");
    assert!(
        fixture
            .refusal("--real-owner-home", claimed.to_str().unwrap())
            .contains("not this account's home")
    );
}

#[test]
fn shared_folders_and_roots_without_a_sentinel_are_refused() {
    let fixture = Fixture::new();
    let shared = fixture.path("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        fixture
            .refusal("--router-root", shared.to_str().unwrap())
            .contains("0700")
    );
    // The crate's own folder is outside system temp, as a lasting root would be.
    let outside = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(require_preview_root(outside.path()).is_err());
    std::fs::write(outside.path().join(ACCOUNTS_ROOT_SENTINEL), b"").unwrap();
    require_preview_root(outside.path()).unwrap();
}

#[test]
fn populated_temporary_roots_require_preview_ownership() {
    let fixture = Fixture::new();
    let root = fixture.path("root");
    std::fs::write(root.join("credentials.sqlite"), b"keep-me").unwrap();
    assert!(
        fixture
            .validate(None)
            .unwrap_err()
            .to_string()
            .contains("positive preview ownership")
    );
    std::fs::write(fixture.path(STATE_SENTINEL), b"preview").unwrap();
    fixture.validate(None).unwrap();
}

#[test]
fn protected_ports_are_refused_for_both_outgoing_origins() {
    let fixture = Fixture::new();
    for port in PROTECTED_PORTS.into_iter().chain([0]) {
        for (flag, scheme) in [
            ("--sign-in-origin", "http"),
            ("--central-link-origin", "ws"),
        ] {
            let origin = format!("{scheme}://127.0.0.1:{port}");
            assert!(
                fixture
                    .refusal(flag, &origin)
                    .contains("not available to a preview"),
                "{flag} {origin}"
            );
        }
    }
}

#[test]
fn only_numeric_loopback_origins_are_accepted() {
    let fixture = Fixture::new();
    for (flag, origin) in [
        ("--sign-in-origin", "https://127.0.0.1:45003"),
        ("--sign-in-origin", "http://localhost:45003"),
        ("--sign-in-origin", "http://127.0.0.1"),
        ("--sign-in-origin", "http://127.0.0.1:45003/other"),
        ("--central-link-origin", "http://127.0.0.1:45004"),
        ("--central-link-origin", "ws://central.example:45004"),
    ] {
        assert!(
            fixture.refusal(flag, origin).contains("127.0.0.1:PORT"),
            "{flag} {origin}"
        );
    }
}

#[test]
fn codex_requires_a_pair_and_keeps_the_host_port_separate() {
    let fixture = Fixture::new();
    let file = fixture.path("account/.codex-router-debug/token");
    std::fs::write(&file, "preview").unwrap();
    let token = file.to_str().unwrap();
    for single in [
        ["--codex-proxy-port", "18992"],
        ["--codex-token-file", token],
    ] {
        let error = fixture.launch_with(None, false, &single).unwrap_err();
        assert!(error.to_string().contains("together"));
    }
    for resume in [false, true] {
        let mut flags = ["--codex-proxy-port", "19742", "--codex-token-file", token];
        let error = fixture.launch_with(None, resume, &flags).unwrap_err();
        assert!(error.to_string().contains("not available"));
        flags[1] = "18992";
        let launch = fixture.launch_with(None, resume, &flags).unwrap();
        assert_eq!(launch.port, 45001);
        let route = launch.codex_proxy.unwrap();
        assert_eq!(route.port, 18992);
        assert_eq!(route.token_file, file);
    }
}

#[test]
fn codex_refuses_production_tokens_including_links() {
    let fixture = Fixture::new();
    for name in [".codex", ".codex-router"] {
        let file = fixture.path("account").join(name).join("token");
        std::fs::write(&file, "protected").unwrap();
        let alias = fixture.path(name);
        symlink(&file, &alias).unwrap();
        for path in [file, alias] {
            let token = path.to_str().unwrap();
            let flags = ["--codex-proxy-port", "18992", "--codex-token-file", token];
            let error = fixture.launch_with(None, false, &flags).unwrap_err();
            assert!(error.to_string().contains("production"));
        }
    }
}
