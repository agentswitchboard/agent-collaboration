#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use switchboard_session_store::ProviderSessionRecord;

#[tokio::test]
async fn multi_endpoint_pins_are_write_once_and_missing_rows_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&dir.path().join("provider.sqlite"))
            .await
            .unwrap(),
    ));
    let id = AccountProfileId::new_v7(5, [4; 10]);
    let service = String::from(id);
    let machine = service.parse().unwrap();
    let pins = ProviderSessionAccountPinStore::new(
        store.clone(),
        service.clone().try_into().unwrap(),
        machine,
    );
    use switchboard_account_contracts::{
        AccountProfile, CredentialClass, ProfileAdminStatus, ProfileHomeKind,
    };
    let path = dir.path().join("accounts.sqlite");
    let accounts = switchboard_account_store::AccountStore::open(&path)
        .await
        .unwrap();
    let accounts = Arc::new(accounts);
    pins.bind_accounts(Arc::downgrade(&accounts)).unwrap();
    assert!(Arc::ptr_eq(
        &accounts,
        &pins.accounts.lock().unwrap().upgrade().unwrap()
    ));
    assert!(pins.bind_accounts(Arc::downgrade(&accounts)).is_err());
    for (index, endpoint, harness) in [
        (1, "codex-local", AccountHarnessKind::Codex),
        (2, "cursor-local", AccountHarnessKind::Cursor),
        (3, "grok-local", AccountHarnessKind::GrokBuild),
        (4, "claude-local", AccountHarnessKind::Claude),
        (5, "antigravity-local", AccountHarnessKind::Antigravity),
    ] {
        let id = AccountProfileId::new_v7(5, [index; 10]);
        let second = AccountProfileId::new_v7(6, [index; 10]);
        for profile_id in [id, second] {
            accounts
                .save_profile(&AccountProfile {
                    profile_id,
                    label: format!("profile-{}", profile_id.as_uuid())
                        .try_into()
                        .unwrap(),
                    harness,
                    home: ProfileHomeKind::ManagedIsolated,
                    credential: CredentialClass::Personal {
                        owner_person_id: service.parse().unwrap(),
                    },
                    admin_status: ProfileAdminStatus::Enabled,
                    weekly_quota_floor_bps: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    principal_slot_id: None,
                })
                .await
                .unwrap();
        }
        let target:ProviderRef=serde_json::from_value(serde_json::json!({"endpoint":{"serviceId":service,"endpointId":endpoint},"sessionId":endpoint})).unwrap();
        let human = ProviderIdentity::try_human("fixture".into()).unwrap();
        let session = SessionRef {
            machine_id: pins.machine.clone(),
            session_id: endpoint.parse().unwrap(),
        };
        assert!(pins.pinned_profile(&session).await.is_err());
        store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                target,
                antigravity_account_id: (harness == AccountHarnessKind::Antigravity)
                    .then_some(id.as_uuid()),
                working_directory: "/fixture".to_owned().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: human.clone(),
                approver: human,
                updated_at_ms: 10,
                resume: Default::default(),
            })
            .await
            .unwrap();
        assert_eq!(pins.pinned_profile(&session).await.unwrap(), None);
        assert_eq!(pins.pin_if_absent(&session, id).await.unwrap(), id);
        assert_eq!(pins.pin_if_absent(&session, second).await.unwrap(), id);
        assert_eq!(pins.pinned_profile(&session).await.unwrap(), Some(id));
    }
}
