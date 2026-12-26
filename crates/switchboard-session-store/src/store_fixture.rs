#![expect(
    clippy::expect_used,
    reason = "A broken store fixture must fail the calling test"
)]
//! Common SQLite fixture for controller and Host tests.
use collaboration_protocol::SessionRef;
use std::sync::Arc;
use switchboard_session_store_contracts::ProviderSessionRecord;

use collaboration_protocol::{
    CodexGeneration, EndpointId, EndpointRef, GenerationNumber, NonEmptyText, ProviderBindingId,
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence,
    ProviderCapabilityName, ProviderCapabilityStatus, ProviderIdentity, ProviderKind,
    ProviderRequestedPolicy, ProviderRuntimeIdentity, ProviderTransport, RouterAccess, SessionId,
    UuidIdentity,
};

use crate::ProviderOperationStore;
use std::path::{Path, PathBuf};
use switchboard_session_store_contracts::ProviderSessionResumeInputs;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

pub struct StoreFixture<Clock> {
    pub clock: Arc<Clock>,
    pub store: Arc<AsyncMutex<ProviderOperationStore>>,
    pub path: PathBuf,
    pub binding: ProviderBindingIdentity,
    root: tempfile::TempDir,
}

impl<Clock> StoreFixture<Clock> {
    pub async fn new(clock: Arc<Clock>) -> Self {
        let root = tempfile::Builder::new()
            .prefix(&format!("session-store-{}-", std::process::id()))
            .tempdir()
            .expect("root");
        let path = root.path().join("operations.sqlite");
        let store = ProviderOperationStore::open(&path)
            .await
            .expect("real store");
        Self {
            clock,
            store: Arc::new(AsyncMutex::new(store)),
            path,
            binding: mock_binding(),
            root,
        }
    }

    pub async fn record_session(&self, name: &str) -> SessionRef {
        let identity: ProviderIdentity = serde_json::from_value(serde_json::json!({
            "humanId": "fixture-owner",
        }))
        .expect("identity");
        let session = SessionRef {
            endpoint: self.binding.endpoint.clone(),
            session_id: SessionId::try_from(name.to_owned()).expect("session ID"),
        };
        self.store
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                account_profile_id: None,
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: session.clone(),
                working_directory: absolute_record_path(self.root.path()),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: identity.clone(),
                approver: identity,
                updated_at_ms: 0,
                resume: ProviderSessionResumeInputs {
                    requested_mode: Some("original".into()),
                    ..Default::default()
                },
            })
            .await
            .expect("record setup");
        session
    }
}

fn absolute_record_path(path: &Path) -> collaboration_protocol::ProviderWorkingDirectory {
    path.display()
        .to_string()
        .try_into()
        .expect("working directory")
}

pub fn mock_binding() -> ProviderBindingIdentity {
    let uuid = || UuidIdentity::try_from(Uuid::now_v7().to_string()).expect("UUID");
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: uuid(),
            endpoint_id: EndpointId::try_from("cursor-local".to_owned()).expect("endpoint"),
        },
        binding_id: ProviderBindingId::try_from("fixture-cursor-binding".to_owned())
            .expect("binding"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::Cursor,
            runtime_name: NonEmptyText::try_from("cursor".to_owned()).expect("runtime"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: uuid(),
            generation: GenerationNumber::try_from(1).expect("generation"),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}
