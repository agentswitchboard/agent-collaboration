use super::*;

/// The tools need the Router's place in Switchboard. Without it nothing is written.
#[tokio::test]
async fn a_mac_that_is_not_enrolled_gets_no_setup() {
    let folder = tempfile::tempdir().unwrap();
    let (root, home) = (folder.path().join("router"), folder.path().join("home"));
    for path in [&root, &home.join(".codex"), &home.join(".claude")] {
        std::fs::create_dir_all(path).unwrap();
    }
    let router = crate::provider_mcp_servers::router_endpoints(([127, 0, 0, 1], 1).into());
    let settings = PersonalSettings::in_home(home.clone());
    set_up(root.clone(), settings, router, Arc::new(NoClaude)).await;
    assert_eq!(std::fs::read_dir(home.join(".codex")).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(home.join(".claude")).unwrap().count(), 0);
    assert!(!root.join("harness-setup.json").exists());
}
