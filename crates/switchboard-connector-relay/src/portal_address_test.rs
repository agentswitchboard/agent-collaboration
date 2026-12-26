use super::*;

const WORKSPACE: &str = "019a0004-0000-7000-8000-000000000001";

fn accept(address: &PortalAddress, url: &str) -> bool {
    let workspace = WORKSPACE.parse().unwrap();
    address.accept(url.parse().unwrap(), &workspace).is_ok()
}

#[test]
fn only_the_portal_of_the_first_answer_and_this_workspace_is_accepted() {
    let address = PortalAddress::default();
    let path = format!("/workspaces/{WORKSPACE}/mcp");
    for refused in [
        format!("http://portal.example{path}"),
        format!("https://user@portal.example{path}"),
        format!("https://portal.example{path}?tools=direct"),
        format!("https://portal.example{path}#x"),
        "https://portal.example/workspaces/019a0004-0000-7000-8000-000000000002/mcp".to_owned(),
        "https://portal.example/".to_owned(),
    ] {
        assert!(!accept(&address, &refused), "{refused}");
    }
    // A refused answer decides nothing about the address.
    assert!(accept(&address, &format!("https://portal.example{path}")));
    assert!(accept(
        &address,
        &format!("https://portal.example:443{path}")
    ));
    assert!(!accept(
        &address,
        &format!("https://portal.example:444{path}")
    ));
    assert!(!accept(&address, &format!("https://other.example{path}")));
    assert!(accept(&address, &format!("https://portal.example{path}")));
}
