use super::*;
use std::fs;

struct Mac {
    folder: tempfile::TempDir,
    context: CliContext,
}

impl Mac {
    /// Only Codex was used here, so that no installed Claude is started.
    fn with_codex() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::create_dir(folder.path().join("router")).unwrap();
        fs::write(home.join(".codex/config.toml"), "model = \"mine\"\n").unwrap();
        let context = CliContext::new(vec![("HOME".to_owned(), home.display().to_string())]);
        Self { folder, context }
    }

    fn codex_settings(&self) -> String {
        fs::read_to_string(self.folder.path().join("home/.codex/config.toml")).unwrap()
    }

    async fn run(
        &self,
        arguments: &[&str],
        router_port: Option<u16>,
    ) -> (Result<(), SetupCommandError>, String) {
        let arguments = arguments.iter().map(OsString::from).collect();
        let SetupParseOutcome::Run(command) = SetupCommand::parse(arguments).unwrap() else {
            panic!("these arguments ask for help");
        };
        let router = router_port
            .map(|port| codex_router_host::router_endpoints(([127, 0, 0, 1], port).into()));
        let mut stdout = Vec::new();
        let result = run_with_router(
            command,
            &self.folder.path().join("router"),
            router,
            &self.context,
            Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
            &mut stdout,
        )
        .await;
        (result, String::from_utf8(stdout).unwrap())
    }
}

#[tokio::test]
async fn setup_goes_in_shows_and_comes_out_again() {
    // Arrange
    let mac = Mac::with_codex();
    let own = mac.codex_settings();

    // Act
    let (applied, told) = mac.run(&["apply"], Some(23_456)).await;
    let with_ours = mac.codex_settings();
    let (_, shown) = mac.run(&["show"], Some(23_456)).await;
    let (_, moved) = mac.run(&["show"], Some(23_457)).await;
    let (undone, _) = mac.run(&["undo"], None).await;
    let (_, off) = mac.run(&["show", "--json"], None).await;

    // Assert
    applied.unwrap();
    undone.unwrap();
    assert!(told.contains("are set up"), "{told}");
    assert!(with_ours.starts_with(&own) && with_ours.contains("127.0.0.1:23456"));
    assert!(shown.starts_with("setup: on\n"), "{shown}");
    assert!(shown.contains("Codex: 3 of 3 servers"), "{shown}");
    assert!(shown.contains("Claude: not used on this Mac"), "{shown}");
    assert!(
        moved.contains("has an earlier address of this Router"),
        "{moved}"
    );
    assert_eq!(mac.codex_settings(), own);
    let off: serde_json::Value = serde_json::from_str(&off).unwrap();
    assert_eq!(off["enabled"], false);
}

#[tokio::test]
async fn what_is_printed_for_dotfiles_is_only_ours_and_each_part_can_be_read() {
    let mac = Mac::with_codex();

    let (printed, text) = mac.run(&["show", "--print"], Some(23_456)).await;

    printed.unwrap();
    assert!(!text.contains("mine"));
    let parts: Vec<(&str, &str)> = text
        .split("# ~/")
        .filter_map(|part| part.split_once('\n'))
        .collect();
    assert_eq!(parts.len(), 6, "{text}");
    for (file, entries) in parts {
        if file.ends_with("json") {
            serde_json::from_str::<serde_json::Value>(entries).unwrap();
        } else if file.ends_with("toml") {
            assert_eq!(entries.matches("[mcp_servers.").count(), 3, "{entries}");
        }
    }
}

#[tokio::test]
async fn without_a_running_router_apply_changes_nothing_and_says_why() {
    let mac = Mac::with_codex();
    let own = mac.codex_settings();

    let (applied, _) = mac.run(&["apply"], None).await;

    assert!(matches!(applied, Err(SetupCommandError::RouterNotRunning)));
    assert_eq!(mac.codex_settings(), own);
}

#[test]
fn a_debug_build_may_not_change_the_settings_of_this_macs_user() {
    let owner = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap()
        .dir;
    let context = |home: Option<&Path>| {
        let home = home.map(|home| ("HOME".to_owned(), home.display().to_string()));
        CliContext::new(home.into_iter().collect())
    };
    let elsewhere = tempfile::tempdir().unwrap();

    assert!(!may_change(&context(Some(&owner)), elsewhere.path()));
    assert!(!may_change(
        &context(Some(&owner)),
        &owner.join(crate::DEFAULT_ROUTER_ROOT_DIR)
    ));
    assert!(!may_change(&context(None), elsewhere.path()));
    assert!(may_change(
        &context(Some(elsewhere.path())),
        elsewhere.path()
    ));
}

/// Codex can keep its settings elsewhere, and a link can lead there.
#[test]
fn a_debug_build_may_not_change_a_codex_home_of_this_macs_user() {
    let owner = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap()
        .dir;
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("link");
    std::os::unix::fs::symlink(&owner, &link).unwrap();
    let may = |codex_home: &Path| {
        let environment = [("HOME", elsewhere.path()), ("CODEX_HOME", codex_home)];
        let environment = environment
            .map(|(name, path)| (name.to_owned(), path.display().to_string()))
            .to_vec();
        may_change(&CliContext::new(environment), elsewhere.path())
    };
    for of_owner in [
        owner.clone(),
        owner.join(".codex"),
        owner.join("not-there/yet"),
        link.join(".codex"),
    ] {
        assert!(!may(&of_owner), "{}", of_owner.display());
    }
    assert!(may(&elsewhere.path().join("codex")));
}

#[test]
fn setup_help_names_its_actions() {
    let Ok(SetupParseOutcome::Help(help)) = SetupCommand::parse(vec!["--help".into()]) else {
        panic!("--help gives the help text");
    };
    for action in ["show", "apply", "undo", "--router-root"] {
        assert!(help.contains(action), "{help}");
    }
}
