use crate::{service::Service, wire_mapping};
use central_link_protocol::person_link_rpc::ProfileExtensionDiscoveryWire;
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::*;
use switchboard_credential_custody::skill_projection::synced_workspaces;
use workspace_ids::WorkspaceId;

struct Commands {
    revision: u64,
    names: Vec<String>,
    observed: i64,
}
#[derive(Default)]
struct Observations {
    revisions: BTreeMap<WorkspaceId, u64>,
    commands: BTreeMap<(AccountProfileId, WorkspaceId), Commands>,
}
#[derive(Default)]
pub(crate) struct Discovery(Mutex<Observations>);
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
impl Service {
    pub(crate) async fn discoveries(
        &self,
        kind: AccountHarnessKind,
    ) -> BTreeMap<AccountProfileId, Vec<ProfileExtensionDiscoveryWire>> {
        let mut found = BTreeMap::<_, Vec<_>>::new();
        let Ok(rows) = self.accounts.store().list_projections(kind).await else {
            return found;
        };
        if rows.is_empty() {
            return found;
        }
        let root = self.root.clone();
        let Ok(Ok(copies)) = tokio::task::spawn_blocking(move || synced_workspaces(&root)).await
        else {
            return found;
        };
        let Ok(state) = self.discovery.0.lock() else {
            return found;
        };
        for row in rows {
            let Some(copy) = copies.iter().find(|w| {
                w.workspace_id == row.workspace_id && w.bundle.revision == row.report.revision
            }) else {
                continue;
            };
            let names = copy.bundle.skills.iter().map(|s| s.name.clone()).collect();
            let probe = match state
                .commands
                .get(&(row.profile_id, row.workspace_id.clone()))
            {
                Some(c)
                    if kind == AccountHarnessKind::Claude && c.revision == row.report.revision =>
                {
                    ExtensionDiscoveryProbe::Claude {
                        commands: &c.names,
                        session_workspace_id: &row.workspace_id,
                        observed_at_ms: c.observed,
                    }
                }
                _ => ExtensionDiscoveryProbe::Unchecked,
            };
            let mut result =
                evaluate_extension_discovery(row.workspace_id.clone(), &row.report, names, probe);
            result.error_code = row.error_code;
            if let Ok(entry) = wire_mapping::discovery(result) {
                found.entry(row.profile_id).or_default().push(entry);
            }
        }
        found
    }
}

#[cfg(test)]
#[path = "discovery_test.rs"]
mod tests;
