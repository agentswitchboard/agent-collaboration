use super::*;
#[test]
fn commands_belong_to_one_revision_and_workspace() {
    let discovery = Discovery::default();
    let id = AccountProfileId::new_v7(1, [3; 10]);
    let a: WorkspaceId = "019f0000-0000-7000-8000-000000000001"
        .parse()
        .expect("workspace a");
    let b: WorkspaceId = "019f0000-0000-7000-8000-000000000002"
        .parse()
        .expect("workspace b");
    for workspace in [&a, &b] {
        discovery.reset(workspace, 1, AccountHarnessKind::Claude);
        discovery.observe(id, workspace.clone(), vec!["switchboard:one".into()], 7);
    }
    discovery.reset(&a, 2, AccountHarnessKind::Codex);
    let state = discovery.0.lock().expect("discovery");
    assert!(!state.commands.contains_key(&(id, a)));
    assert_eq!(
        state.commands.get(&(id, b)).map(|entry| entry.observed),
        Some(7)
    );
}
