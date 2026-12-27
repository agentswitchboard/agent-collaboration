use super::*;

#[test]
fn off_stays_off_and_a_file_that_does_not_say_it_stops_everything() {
    let root = tempfile::tempdir().unwrap();
    assert_eq!(is_enabled(root.path()), Ok(true));
    let mut switch = Switch::hold(root.path()).unwrap();
    assert_eq!(
        Switch::hold(root.path()).err(),
        Some(SwitchProblem::Busy),
        "one at a time"
    );
    switch.set(false).unwrap();
    drop(switch);
    assert_eq!(is_enabled(root.path()), Ok(false));
    for text in [
        "",
        "{",
        "{\"version\":2,\"enabled\":true}",
        "{\"version\":1}",
    ] {
        fs::write(root.path().join(SWITCH), text).unwrap();
        assert_eq!(is_enabled(root.path()), Err(SwitchProblem::Unreadable));
        assert!(Switch::hold(root.path()).is_err());
        assert_eq!(fs::read_to_string(root.path().join(SWITCH)).unwrap(), text);
    }
}
