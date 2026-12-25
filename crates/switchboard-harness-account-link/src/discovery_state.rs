use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId};
use workspace_ids::WorkspaceId;
pub(crate) struct Commands {
    pub(crate) revision: u64,
    pub(crate) names: Vec<String>,
    pub(crate) observed: i64,
}
#[derive(Default)]
pub(crate) struct Observations {
    revisions: BTreeMap<WorkspaceId, u64>,
    pub(crate) commands: BTreeMap<(AccountProfileId, WorkspaceId), Commands>,
}
#[derive(Default)]
pub(crate) struct Discovery(pub(crate) Mutex<Observations>);
impl Discovery {
    pub fn observe(
        &self,
        profile: AccountProfileId,
        workspace: WorkspaceId,
        names: Vec<String>,
        observed: i64,
    ) {
        let Ok(mut state) = self.0.lock() else { return };
        if let Some(revision) = state.revisions.get(&workspace).copied() {
            state.commands.insert(
                (profile, workspace),
                Commands {
                    revision,
                    names,
                    observed,
                },
            );
        }
    }
    pub fn reset(&self, id: &WorkspaceId, revision: u64, harness: AccountHarnessKind) {
        if let Ok(mut state) = self.0.lock() {
            if state.revisions.get(id).is_some_and(|old| *old > revision) {
                return;
            }
            if harness == AccountHarnessKind::Claude || state.revisions.get(id) != Some(&revision) {
                state.commands.retain(|(_, workspace), _| workspace != id);
            }
            state.revisions.insert(id.clone(), revision);
        }
    }
}
#[cfg(test)]
#[path = "discovery_test.rs"]
mod tests;
