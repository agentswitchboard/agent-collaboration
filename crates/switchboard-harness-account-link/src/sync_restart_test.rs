use super::*;
use switchboard_account_store::ProfileProjection;
use switchboard_credential_custody::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest,
};
use workspace_ids::WorkspaceId;

fn bundle(revision: u64) -> WorkspaceSkillBundle {
    let skills = vec![WorkspaceSkillSpec {
        name: "demo".into(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".into(),
            content: format!("revision {revision}"),
        }],
    }];
    WorkspaceSkillBundle {
        revision,
        expected_digest: workspace_skill_bundle_digest(&skills).expect("digest"),
        skills,
    }
}

#[tokio::test]
async fn boot_replays_current_results_and_reprojects_old_failed_or_missing_rows() {
    for scenario in ["current", "older", "failed", "absent", "incorrect digest"] {
        let root = Arc::new(tempfile::tempdir().expect("root"));
        let id = AccountProfileId::new_v7(1, [1; 10]);
        let workspace: WorkspaceId = ID.parse().expect("workspace");
        let store = AccountStore::open(&root.path().join("store.sqlite"))
            .await
            .expect("store");
        let profile = AccountProfile {
            profile_id: id,
            label: "codex".to_owned().try_into().expect("label"),
            owner_person_id: ID.parse().expect("owner"),
            harness: AccountHarnessKind::Codex,
            auth_method: HarnessAuthMethod::OAuth,
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            created_at_ms: 1,
            updated_at_ms: 1,
            weekly_quota_floor_bps: None,
            local_principal_digest: None,
            principal_slot_id: None,
        };
        store.save_profile(&profile).await.expect("live profile");
        let old = bundle(1);
        let current = bundle(2);
        let initial = if scenario == "older" { &old } else { &current };
        sync_workspace_bundle(root.path(), &workspace, initial).expect("durable workspace");
        let controls = Arc::new(Controls::default());
        *controls.snapshots.projection_root.lock().expect("root") = Some(root.path().to_owned());
        let mut report = controls
            .snapshots
            .project(profile)
            .expect("initial projection")
            .remove(&workspace)
            .expect("workspace")
            .expect("report");
        if scenario == "failed" {
            report.state = ProjectionState::Failed;
            report.observed_digest = None;
        }
        if scenario == "incorrect digest" {
            report.observed_digest = Some("0".repeat(128));
        }
        if scenario != "absent" {
            store
                .upsert_projection(&ProfileProjection {
                    id: ProjectionId::new_v7(1, [7; 10]),
                    profile_id: id,
                    workspace_id: workspace.clone(),
                    report,
                    error_code: None,
                    updated_at_ms: 1,
                })
                .await
                .expect("store previous result");
        }
        if scenario == "older" {
            sync_workspace_bundle(root.path(), &workspace, &current)
                .expect("new copy before crash");
        }
        // No Central report was sent before closing. Keep only the durable files.
        store.close().await.expect("close");
        let controls = Arc::new(Controls::default());
        *controls.snapshots.projection_root.lock().expect("root") = Some(root.path().to_owned());
        let mut f = Fixture::open(root.clone(), controls).await;
        f.drive_until(|f| f.traffic.reports.len() >= 5 && f.passes() >= 2)
            .await;
        assert_eq!(
            f.controls.snapshots.syncs.load(Ordering::SeqCst),
            usize::from(scenario != "current"),
            "{scenario}"
        );
        assert_eq!(f.traffic.reports.len(), 5);
        for harness in crate::wire_mapping::ALL {
            let rows = f
                .traffic
                .reports
                .iter()
                .filter(|r| r.harness == crate::wire_mapping::wire(harness))
                .collect::<Vec<_>>();
            let [row] = rows.as_slice() else {
                panic!("expected one report per harness")
            };
            assert_eq!(row.workspace_id, workspace);
            assert_eq!(row.target_revision, 2);
            if matches!(
                harness,
                AccountHarnessKind::GrokBuild | AccountHarnessKind::Cursor
            ) {
                assert_eq!(row.state, ExtensionProjectionStateWire::Failed);
                assert_eq!(
                    row.last_error_code.as_deref(),
                    Some("harness_not_supported")
                );
            } else {
                assert_eq!(row.state, ExtensionProjectionStateWire::Projected);
                assert_eq!(row.observed_revision, Some(2));
                assert_eq!(
                    row.observed_digest.as_ref().map(|d| d.as_str()),
                    Some(current.expected_digest.as_str())
                );
            }
        }
        let stored = f
            .account
            .0
            .accounts
            .store()
            .list_projections(AccountHarnessKind::Codex)
            .await
            .expect("readback");
        assert_eq!(stored.first().expect("workspace row").report.revision, 2);
        assert_eq!(
            std::fs::read_to_string(
                root.path()
                    .join("skills/switchboard.managed")
                    .join(workspace.as_str())
                    .join("demo/SKILL.md")
            )
            .expect("projected file"),
            "revision 2"
        );
        f.stop().await;
    }
}
