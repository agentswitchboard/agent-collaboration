use crate::{Failure, projection_state::SyncWork, service::Service, wire_mapping};
use central_link_protocol::person_link_rpc::ProfileExtensionDiscoveryWire;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, ExtensionDiscoveryProbe, ProjectionReport,
    ProjectionState, WorkspaceSkillSpec, evaluate_extension_discovery,
};
use switchboard_account_store::ProfileProjection;
use switchboard_workspace_extensions::{claude_lists_skill, skill_projection::verified_workspaces};

/// The stored result already says that this workspace's copy is damaged.
pub(crate) fn records_damage(row: &ProfileProjection) -> bool {
    row.report.state == ProjectionState::Failed
        && row.error_code.as_deref() == Some(Failure::Sync.code())
}

/// Claude does not list every skill, and what it leaves out is not missing.
fn expected_names(kind: AccountHarnessKind, skills: &[WorkspaceSkillSpec]) -> BTreeSet<String> {
    skills
        .iter()
        .filter(|skill| {
            kind != AccountHarnessKind::Claude
                || skill
                    .relative_files
                    .iter()
                    .find(|file| file.path == "SKILL.md")
                    .is_none_or(|entry| claude_lists_skill(&entry.content))
        })
        .map(|skill| skill.name.clone())
        .collect()
}

impl Service {
    pub(crate) async fn discoveries(
        self: &Arc<Self>,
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
        let Ok(Ok(copies)) = tokio::task::spawn_blocking(move || verified_workspaces(&root)).await
        else {
            return found;
        };
        let Ok(state) = self.discovery.0.lock() else {
            return found;
        };
        let mut unrecorded = false;
        for row in rows {
            if copies
                .iter()
                .any(|(id, copy)| id == &row.workspace_id && copy.is_err())
            {
                // The names stand in the damaged copy. The next sync replaces it.
                unrecorded |= !records_damage(&row);
                let report = ProjectionReport {
                    state: ProjectionState::Failed,
                    revision: row.report.revision,
                    observed_digest: None,
                };
                let mut damaged = evaluate_extension_discovery(
                    row.workspace_id,
                    &report,
                    BTreeSet::new(),
                    ExtensionDiscoveryProbe::Unchecked,
                );
                damaged.error_code = Some(Failure::Sync.code().to_owned());
                if let Ok(entry) = wire_mapping::discovery(damaged) {
                    found.entry(row.profile_id).or_default().push(entry);
                }
                continue;
            }
            let Some(copy) = copies
                .iter()
                .filter_map(|(_, entry)| entry.as_ref().ok())
                .find(|w| {
                    w.workspace_id == row.workspace_id && w.bundle.revision == row.report.revision
                })
            else {
                continue;
            };
            let names = expected_names(kind, &copy.bundle.skills);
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
        drop(state);
        if unrecorded {
            self.queue(kind, SyncWork::RecordDamage);
        }
        found
    }
}
