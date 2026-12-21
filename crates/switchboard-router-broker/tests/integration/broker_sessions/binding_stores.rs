//! One registered provider row and its matching credential on disk.
use super::{MACHINE, ORG};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use router_clock::ManualClock;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialWrite, StoredCredentialHarness,
};
use switchboard_router_broker::broker_wire::Binding;
use switchboard_session_registration::{LiveSessions, StoredSessionReadDirectory};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionRecord, ReadScopeNotifier,
    StoredHarness, StoredSessionKind,
};
use tokio::sync::Mutex;

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const ENROLLMENT: &str = "019abcde-f001-7a23-8b45-6789abcdef23";
const WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef24";
const CENTRAL_SESSION: &str = "019abcde-f001-7a23-8b45-6789abcdef25";
const ENDPOINT: &str = "claude-local";
const SESSION: &str = "registered-session";

struct NoRunningSessions;
impl LiveSessions for NoRunningSessions {
    fn is_running(&self, _: &SessionRef) -> bool {
        false
    }
}

pub(super) struct BindingStores {
    pub(super) directory: Arc<StoredSessionReadDirectory>,
    sessions: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    credential: SessionCredentialWrite,
}

impl BindingStores {
    pub(super) async fn open(root: &Path, clock: &ManualClock) -> Self {
        let mut sessions = ProviderOperationStore::open(&root.join("provider-operations.sqlite"))
            .await
            .unwrap();
        let mut credentials = CredentialsStore::open_in_directory_with_clock(root, clock)
            .await
            .unwrap();
        let target: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint":{"serviceId":SERVICE, "endpointId":ENDPOINT}, "sessionId":SESSION
        }))
        .unwrap();
        let owner = ProviderIdentity::try_human("fixture-owner".to_owned()).unwrap();
        let record = ProviderSessionRecord {
            target: target.clone(),
            working_directory: "/fixture/project".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            antigravity_account_id: None,
            updated_at_ms: 10,
            resume: Default::default(),
        };
        let attachment = ProviderRegistrationAttachment {
            machine_id: MACHINE.parse().unwrap(),
            organization_id: ORG.parse().unwrap(),
            enrollment_id: ENROLLMENT.parse().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
        };
        sessions
            .record_provider_launch(
                &record,
                &attachment,
                &ProviderRegistrationLaunch {
                    agent_program: StoredHarness::Claude,
                    session_kind: StoredSessionKind::Ordinary {},
                    creator: ProviderRegistrationCreator::RouterOperator,
                },
            )
            .await
            .unwrap();
        let binding = ProviderSessionBinding::new(CENTRAL_SESSION.parse().unwrap());
        let credential = SessionCredentialWrite::new(
            binding.central_session_id.clone(),
            attachment.machine_id.clone(),
            ORG.into(),
            ENROLLMENT.into(),
            attachment.workspace_id.clone(),
            StoredCredentialHarness::parse("claude").unwrap(),
            SERVICE.into(),
            ENDPOINT.into(),
            SESSION.parse().unwrap(),
            vec![1, 2, 3],
        )
        .unwrap();
        credentials
            .save_session_credential(&credential, 20)
            .await
            .unwrap();
        sessions
            .save_provider_registration(&target, &attachment, &binding, 30)
            .await
            .unwrap();
        let sessions = Arc::new(Mutex::new(sessions));
        let credentials = Arc::new(Mutex::new(credentials));
        let directory = Arc::new(StoredSessionReadDirectory::new(
            sessions.clone(),
            credentials.clone(),
            Arc::new(NoRunningSessions),
        ));
        Self {
            directory,
            sessions,
            credentials,
            credential,
        }
    }

    pub(super) async fn restrict_reads(&self, allowed: Arc<AtomicBool>) -> ReadScopeNotifier {
        self.sessions
            .lock()
            .await
            .restrict_registered_reads(move |_, _| allowed.load(Ordering::SeqCst))
    }

    pub(super) fn registered_binding() -> Binding {
        Binding {
            service_id: SERVICE.into(),
            endpoint_id: ENDPOINT.into(),
            session_id: SESSION.into(),
            workspace_id: Some(WORKSPACE.parse().unwrap()),
            attachment_generation: 1,
        }
    }

    pub(super) async fn advance_attachment(&self) {
        let next = self
            .credential
            .clone()
            .with_attachment_generation(2)
            .unwrap();
        self.credentials
            .lock()
            .await
            .upsert_authorized_session_credential(&next, 40)
            .await
            .unwrap();
    }

    pub(super) async fn withdraw(&self) {
        assert!(
            self.credentials
                .lock()
                .await
                .delete_session_credential(self.credential.central_session_id())
                .await
                .unwrap()
        );
    }
}
