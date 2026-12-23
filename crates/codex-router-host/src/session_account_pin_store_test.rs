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
    for endpoint in ["codex-local", "cursor-local"] {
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
                antigravity_account_id: None,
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
        assert_eq!(
            pins.pin_if_absent(&session, AccountProfileId::new_v7(6, [3; 10]))
                .await
                .unwrap(),
            id
        );
        assert_eq!(pins.pinned_profile(&session).await.unwrap(), Some(id));
    }
}
