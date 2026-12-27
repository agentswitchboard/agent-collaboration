use super::*;

fn arguments(arguments: &[&str]) -> Vec<OsString> {
    arguments.iter().map(OsString::from).collect()
}

#[test]
fn a_fork_always_says_what_it_lacks_and_a_resume_only_when_its_arguments_differ() {
    let fork = notice_before_start(ManagedSessionAction::Fork, &[]).unwrap();
    assert!(fork.contains("no Router tools") && fork.contains("session admit"));
    let resume = |given: &[&str]| {
        notice_before_start(ManagedSessionAction::Resume, &arguments(given)).is_some()
    };
    assert!(!resume(&[]));
    assert!(!resume(&["--no-alt-screen", "go on with the work"]));
    for given in [
        &["-m", "gpt-other"][..],
        &["-mgpt-other"],
        &["--model=gpt-other"],
        &["-c", "features.x=true"],
        &["--cd", "/elsewhere"],
        &["-C/elsewhere"],
        &["--profile", "mine"],
    ] {
        assert!(resume(given), "{given:?}");
    }
}

#[test]
fn an_account_is_named_by_its_folder_and_the_debug_text_has_no_label() {
    let folders = ManagedSessionFolders {
        accounts: vec![CodexAccountFolder {
            codex_home: "/accounts/one".into(),
            label: "person@example.invalid".to_owned(),
        }],
        coverage: ManagedSessionCoverage::Complete,
    };
    let label = folders.label_of(Path::new("/accounts/one"));
    assert_eq!(label, "person@example.invalid");
    assert_eq!(
        folders.label_of(Path::new("/accounts/two")),
        "unnamed account"
    );
    assert!(!format!("{folders:?}").contains("person@"));
}

#[tokio::test]
async fn without_a_router_the_list_says_so_and_the_local_mode_says_nothing() {
    let empty = tempfile::tempdir().unwrap();
    let missing = read_managed_session_folders(Some(empty.path())).await;
    assert!(missing.accounts.is_empty());
    assert_eq!(missing.coverage, ManagedSessionCoverage::Missing);
    assert!(missing.coverage.notice().is_some());
    let local = read_managed_session_folders(None).await;
    assert_eq!(local.coverage.notice(), None);
}
