#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use switchboard_account_contracts::{
    AccountProfile, CredentialClass, ProfileAdminStatus, ProfileHomeKind,
};
use switchboard_session_store::ProviderSessionRecord;

fn profile(seed: u8, harness: AccountHarnessKind) -> AccountProfile {
    AccountProfile {
        profile_id: AccountProfileId::new_v7(6, [seed; 10]),
        label: format!("profile-{seed}").try_into().unwrap(),
        harness,
        credential: CredentialClass::Personal {
            owner_person_id: String::from(AccountProfileId::new_v7(7, [1; 10]))
                .parse()
                .unwrap(),
        },
        admin_status: ProfileAdminStatus::Enabled,
        home: ProfileHomeKind::ManagedIsolated,
        weekly_quota_floor_bps: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        principal_slot_id: None,
    }
}

struct PinFixture {
    _dir: tempfile::TempDir,
    store: Arc<Mutex<ProviderOperationStore>>,
    pins: ProviderSessionAccountPinStore,
    profiles: Arc<AccountStore>,
    service: String,
}

impl PinFixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&dir.path().join("provider.sqlite"))
                .await
                .unwrap(),
        ));
        let service = String::from(AccountProfileId::new_v7(5, [4; 10]));
        let pins = ProviderSessionAccountPinStore::new(
            store.clone(),
            service.clone().try_into().unwrap(),
            service.parse().unwrap(),
        );
        let profiles = Arc::new(
            AccountStore::open(&dir.path().join("accounts.sqlite"))
                .await
                .unwrap(),
        );
        Self {
            _dir: dir,
            store,
            pins,
            profiles,
            service,
        }
    }

    async fn record(&self, endpoint: &str) -> (ProviderRef, SessionRef) {
        let target: ProviderRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": self.service, "endpointId": endpoint},
            "sessionId": endpoint
        }))
        .unwrap();
        let human = ProviderIdentity::try_human("fixture".into()).unwrap();
        self.store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                target: target.clone(),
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
        let session = SessionRef {
            machine_id: self.pins.machine.clone(),
            session_id: endpoint.parse().unwrap(),
        };
        (target, session)
    }
}

#[tokio::test]
async fn multi_endpoint_pins_are_write_once_and_missing_rows_fail_closed() {
    let f = PinFixture::new().await;
    f.pins.bind_profiles(f.profiles.clone()).unwrap();
    for (seed, endpoint, harness) in [
        (1, "codex-local", AccountHarnessKind::Codex),
        (2, "cursor-local", AccountHarnessKind::Cursor),
    ] {
        let own = profile(seed, harness);
        let sibling = profile(seed + 10, harness);
        f.profiles.save_profile(&own).await.unwrap();
        f.profiles.save_profile(&sibling).await.unwrap();
        let missing = SessionRef {
            machine_id: f.pins.machine.clone(),
            session_id: endpoint.parse().unwrap(),
        };
        assert!(f.pins.pinned_profile(&missing).await.is_err());
        let (_, session) = f.record(endpoint).await;
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), None);
        assert_eq!(
            f.pins
                .pin_if_absent(&session, own.profile_id)
                .await
                .unwrap(),
            own.profile_id
        );
        assert_eq!(
            f.pins
                .pin_if_absent(&session, sibling.profile_id)
                .await
                .unwrap(),
            own.profile_id
        );
        assert_eq!(
            f.pins.pinned_profile(&session).await.unwrap(),
            Some(own.profile_id)
        );
    }
}

#[tokio::test]
async fn pins_refuse_another_harness_and_an_unbound_account_store() {
    let f = PinFixture::new().await;
    let claude = profile(1, AccountHarnessKind::Claude);
    let codex = profile(2, AccountHarnessKind::Codex);
    f.profiles.save_profile(&claude).await.unwrap();
    f.profiles.save_profile(&codex).await.unwrap();
    let (codex_target, codex_session) = f.record("codex-local").await;
    assert_eq!(
        f.pins.pin_if_absent(&codex_session, codex.profile_id).await,
        Err(Error::Unavailable),
        "no account store bound yet"
    );
    f.pins.bind_profiles(f.profiles.clone()).unwrap();
    assert_eq!(
        f.pins
            .pin_if_absent(&codex_session, claude.profile_id)
            .await,
        Err(Error::NotSupported)
    );
    assert_eq!(f.pins.pinned_profile(&codex_session).await.unwrap(), None);
    // A Claude profile written onto the Codex session by any other path is not honoured.
    f.store
        .lock()
        .await
        .pin_account_profile_if_absent(&codex_target, claude.profile_id.as_uuid())
        .await
        .unwrap();
    assert_eq!(
        f.pins.pinned_profile(&codex_session).await,
        Err(Error::NotSupported)
    );
    assert_eq!(
        f.pins
            .require_session_harness(&codex_session, AccountHarnessKind::Codex)
            .await,
        Ok(())
    );
    assert_eq!(
        f.pins
            .require_session_harness(&codex_session, AccountHarnessKind::Claude)
            .await,
        Err(Error::NotSupported)
    );
}
