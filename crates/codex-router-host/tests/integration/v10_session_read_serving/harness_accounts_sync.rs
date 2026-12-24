use super::*;
use central_link_protocol::person_link_rpc::{
    ExtensionProjectionStateWire as State, SetMachineProfilePolicyRefusal as Denied,
    SetMachineProfilePolicyReply as Policy, SetMachineProfilePolicyRpc,
    WorkspaceExtensionsReply as Reply, WorkspaceExtensionsRpc,
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use std::os::unix::fs::MetadataExt;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileStorePort, CreditUsagePolicy,
};

async fn policy(j: &Journey, id: &str) -> Policy {
    let call=SetMachineProfilePolicyRpc::request(serde_json::from_value(json!({"target":j.central.organization_id,
        "body":{"machineId":j.machine,"operationId":"019f0000-0000-7000-8000-00000000af15","profileId":id,"harness":"codex","creditPolicy":"allow","weeklyQuotaFloorBps":450}})).expect("policy"));
    SetMachineProfilePolicyRpc::take_reply(owner_rpc(&j.central, call).await)
        .expect("policy answer")
        .body
}

#[tokio::test]
async fn accounts_off_keeps_the_live_machine_without_the_account_lane() {
    let j = Journey::start(false).await;
    let mut linked = false;
    for _ in 0..256 {
        let answer = policy(&j, "019f0000-0000-7000-8000-00000000af16").await;
        if matches!(
            answer,
            Policy::Refused {
                reason: Denied::MachineCapabilityUnsupported {}
            }
        ) {
            linked = true;
            break;
        }
        assert!(matches!(
            answer,
            Policy::Refused {
                reason: Denied::MachineOffline {}
            }
        ));
        tokio::task::yield_now().await;
    }
    assert!(
        linked,
        "expected a connected machine with no account capability"
    );
    let org = j
        .central
        .host
        .central(&j.central.organization_id)
        .await
        .expect("central");
    for sql in [
        "SELECT kid FROM machine_handoff_keys WHERE machine_id=?",
        "SELECT harness FROM machine_harness_snapshots WHERE machine_id=?",
    ] {
        let result = org
            .runtime()
            .statement_host()
            .read(Statement {
                sql,
                args: vec![SqlValue::Text(j.machine.as_str().into())],
            })
            .await
            .expect("rows");
        assert!(result.rows.is_empty());
    }
    assert!(j.runtime.harness_accounts().is_none());
    j.close().await;
}

async fn extension(j: &Journey, body: serde_json::Value) -> Reply {
    let request = WorkspaceExtensionsRpc::request(
        serde_json::from_value(json!({"target":j.central.organization_id,"body":body}))
            .expect("extension command"),
    );
    WorkspaceExtensionsRpc::take_reply(owner_rpc(&j.central, request).await)
        .expect("extension answer")
        .body
}
async fn sync(j: &Journey, serial: u32, expected: State) {
    let answer=extension(j,json!({"operation":"triggerSync","workspaceId":SESSION_WORKSPACE,"machineId":j.machine,"harness":null,
        "operationId":format!("019f0000-0000-7000-8000-{serial:012x}")})).await;
    assert!(matches!(answer, Reply::SyncRequested {}));
    for _ in 0..500 {
        let Reply::Projections{projections,..}=extension(j,json!({"operation":"listProjections","workspaceId":SESSION_WORKSPACE,"machineId":j.machine,
            "after":null,"limit":10})).await else{panic!("projection read refused")};
        if projections.len() == 5
            && projections.iter().all(|p| {
                use central_link_protocol::person_link_rpc::HarnessAccountKindWire as Kind;
                match p.harness {
                    Kind::Codex => p.state == expected,
                    Kind::Claude | Kind::Antigravity => {
                        p.state == State::Projected && p.observed_digest.is_some()
                    }
                    Kind::Cursor | Kind::Grok => {
                        p.state == State::Failed
                            && p.last_error_code.as_deref() == Some("harness_not_supported")
                    }
                }
            })
        {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("sync never produced the five expected results")
}

#[tokio::test]
async fn workspace_sync_repairs_drift_preserves_unchanged_files_and_recovers_after_failure() {
    let j = Journey::start(true).await;
    published(&j.central, &j.machine, None).await;
    j.complete("codex", "nativeApiKey", 40).await;
    let store = j
        .runtime
        .harness_accounts()
        .expect("accounts")
        .controller()
        .store();
    let id = store
        .list_profiles(AccountHarnessKind::Codex)
        .await
        .expect("profiles")
        .first()
        .expect("Codex profile")
        .profile_id;
    let key = String::from(id);
    assert!(matches!(policy(&j, &key).await, Policy::Applied { .. }));
    let saved = store.load_profile(id).await.expect("read").expect("stored");
    assert_eq!(saved.credit_usage_policy, CreditUsagePolicy::Allow);
    assert_eq!(saved.weekly_quota_floor_bps.map(|b| b.as_bps()), Some(450));
    let response=extension(&j,json!({"operation":"upsertBundle","workspaceId":SESSION_WORKSPACE,"operationId":"019f0000-0000-7000-8000-00000000af18",
        "expectedRevision":null,"skills":[{"name":"review","relativeFiles":[{"path":"SKILL.md","content":"# Review"}]}]})).await;
    assert!(matches!(response, Reply::Bundle { .. }));
    sync(&j, 41, State::Projected).await;
    let home = j.root.join("harness-profiles").join(key);
    let file = home
        .join("skills/switchboard.managed")
        .join(SESSION_WORKSPACE)
        .join("review/SKILL.md");
    let fingerprint = || {
        let meta = file.metadata().expect("file");
        (meta.ino(), meta.mtime(), meta.mtime_nsec())
    };
    let before = fingerprint();
    sync(&j, 42, State::Projected).await;
    assert_eq!(fingerprint(), before);
    fs::write(&file, "damaged").expect("change a profile copy");
    sync(&j, 43, State::Projected).await;
    assert_eq!(fs::read_to_string(&file).expect("repaired"), "# Review");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o500)).expect("block profile");
    sync(&j, 44, State::Failed).await;
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).expect("restore access");
    sync(&j, 45, State::Projected).await;
    j.close().await;
}
