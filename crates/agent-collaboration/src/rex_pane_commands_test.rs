use super::named_router_root;
use std::path::PathBuf;

#[test]
fn the_pane_goes_to_the_router_that_the_command_itself_names() {
    let root =
        |words: &[&str]| named_router_root(&words.iter().map(Into::into).collect::<Vec<_>>());
    let own = Some(PathBuf::from("/private/own"));
    let directory = "/private/own/agent-communication";
    let joined = format!("--service-directory={directory}");
    assert_eq!(root(&["whoami", "--service-directory", directory]), own);
    assert_eq!(root(&["message", "inbox", &joined, "--json"]), own);
    // A folder that belongs to no Router, or none at all after the flag.
    assert_eq!(
        root(&["whoami", "--service-directory", "/private/other"]),
        None
    );
    assert_eq!(root(&["whoami", "--service-directory"]), None);
}
