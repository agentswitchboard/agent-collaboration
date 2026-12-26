#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use switchboard_session_store_contracts::ProviderSessionRecord;

struct PinFixture {
    _dir: tempfile::TempDir,
    store: Arc<Mutex<ProviderOperationStore>>,
    pins: ProviderSessionAccountPinStore,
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
        Self {
            _dir: dir,
            store,
            pins,
            service,
        }
    }

    fn session(&self, name: &str) -> SessionRef {
        SessionRef {
            machine_id: self.pins.machine.clone(),
            session_id: name.parse().unwrap(),
        }
    }

    async fn record(&self, endpoint: &str, name: &str) -> SessionRef {
        let target: ProviderRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": self.service, "endpointId": endpoint},
            "sessionId": name
        }))
        .unwrap();
        let human = ProviderIdentity::try_human("fixture".into()).unwrap();
        self.store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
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
        self.session(name)
    }
}

#[tokio::test]
async fn multi_endpoint_pins_are_write_once_and_missing_rows_fail_closed() {
    let f = PinFixture::new().await;
    for endpoint in ["codex-local", "cursor-local"] {
        let first = AccountProfileId::new_v7(6, [1; 10]);
        let second = AccountProfileId::new_v7(6, [2; 10]);
        assert!(f.pins.pinned_profile(&f.session(endpoint)).await.is_err());
        let session = f.record(endpoint, endpoint).await;
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), None);
        assert_eq!(f.pins.pin_if_absent(&session, first).await.unwrap(), first);
        assert_eq!(f.pins.pin_if_absent(&session, second).await.unwrap(), first);
        assert_eq!(f.pins.pinned_profile(&session).await.unwrap(), Some(first));
    }
}

/// The store reports each session's endpoint harness; the controller decides
/// what that permits. Foreign machines and missing rows refuse. (The provider
/// store never records a session on an unknown endpoint.)
#[tokio::test]
async fn each_session_reports_the_harness_its_endpoint_runs() {
    let f = PinFixture::new().await;
    for (endpoint, harness) in [
        ("codex-local", AccountHarnessKind::Codex),
        ("claude-local", AccountHarnessKind::Claude),
        ("cursor-local", AccountHarnessKind::Cursor),
        ("grok-local", AccountHarnessKind::GrokBuild),
    ] {
        let session = f.record(endpoint, endpoint).await;
        assert_eq!(f.pins.session_harness(&session).await, Ok(harness));
    }
    assert_eq!(
        f.pins.session_harness(&f.session("missing")).await,
        Err(Error::Unavailable)
    );
    let foreign = SessionRef {
        machine_id: String::from(AccountProfileId::new_v7(9, [9; 10]))
            .parse()
            .unwrap(),
        session_id: "codex-local".parse().unwrap(),
    };
    assert_eq!(
        f.pins.session_harness(&foreign).await,
        Err(Error::Unavailable)
    );
}
