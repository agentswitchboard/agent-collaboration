//! What the page is told about a workspace's skills: a copy that is damaged while the Host
//! runs, and skills that Claude does not list.
use super::*;
use central_link_protocol::person_link_rpc::{
    ExtensionDiscoveryStatusWire as Status, ProfileExtensionDiscoveryWire,
};
use switchboard_account_store::ProfileProjection;
use switchboard_workspace_extensions::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest,
};
use workspace_ids::WorkspaceId;

fn skill(name: &str, text: &str) -> WorkspaceSkillSpec {
    WorkspaceSkillSpec {
        name: name.into(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".into(),
            content: text.into(),
        }],
    }
}

fn bundle(skills: Vec<WorkspaceSkillSpec>) -> WorkspaceSkillBundle {
    WorkspaceSkillBundle {
        revision: 1,
        expected_digest: workspace_skill_bundle_digest(&skills).expect("digest"),
        skills,
    }
}

fn account(harness: AccountHarnessKind) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(1, [1; 10]),
        label: "counted".to_owned().try_into().expect("label"),
        owner_person_id: ID.parse().expect("owner"),
        harness,
        auth_method: HarnessAuthMethod::OAuth,
        admin_status: ProfileAdminStatus::Enabled,
        credit_usage_policy: CreditUsagePolicy::Disallow,
        created_at_ms: 1,
        updated_at_ms: 1,
        weekly_quota_floor_bps: None,
        local_principal_digest: None,
        principal_slot_id: None,
    }
}

async fn opened(harness: AccountHarnessKind, bundle: &WorkspaceSkillBundle) -> Fixture {
    let root = Arc::new(tempfile::tempdir().expect("root"));
    let store = AccountStore::open(&root.path().join("store.sqlite"))
        .await
        .expect("store");
    store
        .save_profile(&account(harness))
        .await
        .expect("account");
    // The state after a good sync, so that nothing is synced again at the start.
    store
        .upsert_projection(&ProfileProjection {
            id: ProjectionId::new_v7(1, [7; 10]),
            profile_id: account(harness).profile_id,
            workspace_id: ID.parse().expect("workspace"),
            report: ProjectionReport {
                state: ProjectionState::Projected,
                revision: 1,
                observed_digest: Some(bundle.expected_digest.clone()),
            },
            error_code: None,
            updated_at_ms: 1,
        })
        .await
        .expect("row");
    store.close().await.expect("close");
    sync_workspace_bundle(root.path(), &ID.parse().expect("workspace"), bundle).expect("copy");
    let controls = Arc::new(Controls::default());
    *controls.snapshots.projection_root.lock().expect("root") = Some(root.path().to_owned());
    Fixture::open(root, controls).await
}

impl Fixture {
    /// The Codex account's one entry, in the last snapshot that Central got.
    fn told(&self) -> &ProfileExtensionDiscoveryWire {
        let snapshot = self
            .traffic
            .snapshots
            .iter()
            .rfind(|s| s.harness == HarnessAccountKindWire::Codex)
            .expect("Codex snapshot");
        let [entry] = snapshot
            .profiles
            .first()
            .expect("account")
            .extension_discoveries
            .as_slice()
        else {
            panic!("the workspace has one entry")
        };
        entry
    }
    fn codex_reports(&self) -> Vec<&WorkspaceExtensionProjectionRecordWire> {
        self.traffic
            .reports
            .iter()
            .filter(|r| r.harness == HarnessAccountKindWire::Codex)
            .collect()
    }
}

#[tokio::test]
async fn a_copy_damaged_while_running_is_told_as_failed_until_the_next_sync() {
    let skills = vec![skill("plan", "plan"), skill("review", "review")];
    let good = bundle(skills);
    let mut f = opened(AccountHarnessKind::Codex, &good).await;
    f.drive_until(|f| f.codex_reports().len() == 1 && f.passes() >= 2)
        .await;
    f.event().await;
    assert_eq!(
        f.told().written_state,
        ExtensionProjectionStateWire::Projected
    );

    let copy = f._root.path().join("workspace-plugins").join(ID);
    std::fs::remove_dir_all(copy.join("skills/plan")).expect("damage");
    f.event().await;
    f.drive_until(|f| f.codex_reports().len() == 2).await;
    let entry = f.told();
    assert_eq!(entry.workspace_id.as_str(), ID);
    assert_eq!(entry.written_state, ExtensionProjectionStateWire::Failed);
    assert_eq!(entry.discovery_status, Status::Failed);
    assert_eq!(entry.error_code.as_deref(), Some("profile_sync_failed"));
    let reports = f.codex_reports();
    let sync = reports.last().expect("sync row");
    assert_eq!(sync.state, ExtensionProjectionStateWire::Failed);
    assert_eq!(sync.last_error_code.as_deref(), Some("profile_sync_failed"));
    let rows = f
        .account
        .0
        .accounts
        .store()
        .list_projections(AccountHarnessKind::Codex)
        .await
        .expect("rows");
    let row = rows.first().expect("row");
    assert_eq!(row.report.state, ProjectionState::Failed);
    assert_eq!(row.error_code.as_deref(), Some("profile_sync_failed"));

    // It is told once, repaired by nobody, and waits for no clock of its own.
    let sent = f.traffic.snapshots.len();
    f.event().await;
    assert_eq!(
        (f.traffic.snapshots.len(), f.codex_reports().len()),
        (sent, 2)
    );
    assert!(!copy.join("skills/plan").exists());

    let request = SyncWorkspaceExtensions {
        operation_id: ID.to_owned().try_into().expect("operation"),
        harness: HarnessAccountKindWire::Codex,
        bundle: serde_json::from_value(json!({
            "workspaceId": ID, "bundleRevision": 1, "digest": good.expected_digest,
            "updatedByPersonId": ID, "updatedAt": 1,
            "skills": good.skills,
        }))
        .expect("wire bundle"),
    };
    assert!(matches!(
        f.account.0.clone().sync_bundle(request).await,
        Ok(SyncWorkspaceExtensionsReply::Accepted {})
    ));
    f.drive_until(|f| f.codex_reports().len() == 3).await;
    f.event().await;
    assert_eq!(
        f.codex_reports().last().expect("repair").state,
        ExtensionProjectionStateWire::Projected
    );
    assert_eq!(
        f.told().written_state,
        ExtensionProjectionStateWire::Projected
    );
    assert_eq!(f.told().error_code, None);
    f.stop().await;
}

#[tokio::test]
async fn a_skill_that_claude_does_not_list_is_not_missing() {
    use AccountHarnessKind::{Claude, Codex};
    let hidden = "---\nuser-invocable: false\n---\nbody";
    let copy = bundle(vec![
        skill("plan", "plan"),
        skill("quiet", hidden),
        skill("review", "review"),
    ]);
    let workspace: WorkspaceId = ID.parse().expect("workspace");
    let f = opened(Claude, &copy).await;
    let link = &f.account.0;
    let id = account(Claude).profile_id;
    for (listed, status, missing) in [
        (&["plan", "review"][..], Status::Matched, &[][..]),
        (&["review"][..], Status::Partial, &["plan"][..]),
    ] {
        let commands = listed.iter().map(|n| format!("switchboard:{n}")).collect();
        link.discovery.observe(id, workspace.clone(), commands, 7);
        let told = link.discoveries(Claude).await;
        let [entry] = told.get(&id).expect("account").as_slice() else {
            panic!("one workspace")
        };
        assert_eq!(entry.expected_skill_names, ["plan", "review"]);
        assert_eq!(entry.missing_skill_names, missing);
        assert_eq!(entry.discovery_status, status);
    }
    f.stop().await;

    // The other programs list it, so for them it stays expected.
    let mut f = opened(Codex, &copy).await;
    f.drive_until(|f| f.codex_reports().len() == 1 && f.passes() >= 2)
        .await;
    f.event().await;
    assert_eq!(f.told().expected_skill_names, ["plan", "quiet", "review"]);
    f.stop().await;
}
