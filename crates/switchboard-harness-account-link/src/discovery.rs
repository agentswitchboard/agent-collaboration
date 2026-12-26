use crate::{service::Service, wire_mapping};
use central_link_protocol::person_link_rpc::ProfileExtensionDiscoveryWire;
use std::collections::BTreeMap;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, ExtensionDiscoveryProbe, evaluate_extension_discovery,
};
use switchboard_workspace_extensions::skill_projection::verified_workspaces;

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
        let Ok(Ok(copies)) = tokio::task::spawn_blocking(move || verified_workspaces(&root)).await
        else {
            return found;
        };
        let Ok(state) = self.discovery.0.lock() else {
            return found;
        };
        for row in rows {
            let Some(copy) = copies
                .iter()
                .filter_map(|(_, entry)| entry.as_ref().ok())
                .find(|w| {
                    w.workspace_id == row.workspace_id && w.bundle.revision == row.report.revision
                })
            else {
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
