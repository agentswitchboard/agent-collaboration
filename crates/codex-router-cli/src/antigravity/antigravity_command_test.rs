use super::{AccountCommand, AntigravityCommand, ArgumentParser, no_browser_mode, parse};

#[test]
fn remote_login_is_overridable_for_add_and_login() {
    for key in [
        "SSH_CONNECTION",
        "SSH_CLIENT",
        "SSH_TTY",
        "REX_SESSION",
        "REX_PANE_ID",
        "REX_CLIENT",
        "SSH_CUSTOM",
    ] {
        let env = || [(key.into(), "yes".into())].into_iter();
        assert!(no_browser_mode(None, env()));
        assert!(!no_browser_mode(Some(false), env()));
    }
    assert!(!no_browser_mode(
        None,
        [("SSH_TTY".into(), "".into()), ("USER".into(), "rex".into())].into_iter()
    ));
    for verb in ["add", "login"] {
        let command = |flags: &[&str]| {
            parse(&mut ArgumentParser::new(
                [verb, "--label", "test", "--router-root", "/fixture"]
                    .into_iter()
                    .chain(flags.iter().copied())
                    .map(Into::into)
                    .collect(),
            ))
        };
        assert!(command(&["--browser", "--no-browser"]).is_err());
        for (flag, want) in [("--browser", false), ("--no-browser", true)] {
            let AccountCommand::Antigravity(
                AntigravityCommand::Add { no_browser, .. }
                | AntigravityCommand::Login { no_browser, .. },
            ) = command(&[flag]).unwrap()
            else {
                panic!("expected native login")
            };
            assert_eq!(no_browser, want);
        }
    }
}

#[test]
fn refuses_temporary_profile_before_opening_the_registry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("router");
    let link = dir.path().join("alias");
    std::os::unix::fs::symlink("/tmp", &link).unwrap();
    for path in [
        std::path::PathBuf::from("/tmp"),
        "/private/tmp".into(),
        link,
    ] {
        let home = path.join(dir.path().file_name().unwrap()).join("profile");
        let args = [
            "account",
            "antigravity",
            "add",
            "--label",
            "test",
            "--router-root",
            root.to_str().unwrap(),
            "--profile-home",
            home.to_str().unwrap(),
        ];
        let error = crate::run_with_io(
            args.map(Into::into),
            &crate::CliContext::new(vec![]),
            &mut Vec::new(),
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("ephemeral"), "{error}");
        assert!(!root.exists());
        assert!(!home.exists());
    }
}
