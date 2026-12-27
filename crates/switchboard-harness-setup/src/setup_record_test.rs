use super::*;

#[test]
fn one_setup_runs_at_a_time_and_the_next_reads_what_it_wrote() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        is_enabled(root.path()).unwrap(),
        "it is on until it is turned off"
    );
    let mut first = SetupRecord::open(root.path()).unwrap();
    assert!(matches!(
        SetupRecord::open(root.path()),
        Err(RecordError::Busy)
    ));
    let added = Added {
        rules: vec!["r".to_owned()],
        filled: vec![vec![], vec!["a".to_owned()]],
        before: Some(Emptiness::Blank(" \n".to_owned())),
        ..Added::default()
    };
    first.set_added(SettingsFile::CodexServers, &added).unwrap();
    first.set_enabled(false).unwrap();
    drop(first);
    let next = SetupRecord::open(root.path()).unwrap();
    assert!(!next.is_enabled() && !is_enabled(root.path()).unwrap());
    assert_eq!(next.added(SettingsFile::CodexServers), added);
    assert_eq!(next.added(SettingsFile::ClaudeRules), Added::default());
}

/// Without a record it is not known what is ours, so nothing may be changed.
#[test]
fn a_record_that_cannot_be_read_stops_the_setup() {
    let root = tempfile::tempdir().unwrap();
    for text in [
        "",
        "{",
        "{\"version\":2,\"enabled\":true}",
        "{\"version\":1}",
    ] {
        fs::write(root.path().join(RECORD), text).unwrap();
        assert!(
            matches!(
                SetupRecord::open(root.path()),
                Err(RecordError::Unusable(_))
            ),
            "{text}"
        );
        assert_eq!(fs::read_to_string(root.path().join(RECORD)).unwrap(), text);
    }
}

#[test]
fn only_the_first_state_of_a_file_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("settings");
    let record = SetupRecord::open(root.path()).unwrap();
    record
        .keep_first_copy(SettingsFile::ClaudeRules, &path)
        .unwrap();
    for text in ["first", "second"] {
        fs::write(&path, text).unwrap();
        record
            .keep_first_copy(SettingsFile::ClaudeRules, &path)
            .unwrap();
    }
    let copy = root.path().join(COPIES).join("claude-settings.json");
    assert_eq!(fs::read_to_string(copy).unwrap(), "first");
}
