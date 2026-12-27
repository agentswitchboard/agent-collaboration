use super::*;

#[test]
fn the_last_line_says_when_the_running_router_has_another_version() {
    let other = last_line(Some("0.0.1"));
    assert!(other.contains(VERSION) && other.contains("the Router that runs is 0.0.1"));
    assert!(other.contains("until it is started again"));
    for (running, words) in [
        (Some(VERSION), "the same as the running Router"),
        (None, VERSION),
    ] {
        let line = last_line(running);
        assert!(
            line.contains(words) && !line.contains("started again"),
            "{line}"
        );
    }
}
