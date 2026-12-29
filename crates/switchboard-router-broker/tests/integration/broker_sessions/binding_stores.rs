//! Broker bindings over managed and interactive sessions on disk.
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
use switchboard_session_store::{ProviderOperationStore, ReadScopeNotifier};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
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
            account_profile_id: None,
            desired_state: Default::default(),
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
                    central_grant_origin: false,
                    agent_program: StoredHarness::Claude,
                    session_kind: StoredSessionKind::Ordinary {},
                    creator: ProviderRegistrationCreator::RouterOperator,
                },
            )
            .await
            .unwrap();
        let binding = ProviderSessionBinding::new(CENTRAL_SESSION.parse().unwrap());
        let credential = Self::credential_for(SESSION);
        credentials
            .save_session_credential(&credential, 20)
            .await
            .unwrap();
        sessions
            .save_provider_registration(&target, &attachment, &binding, 30)
            .await
            .unwrap();
        Self::new(sessions, credentials, credential)
    }

    fn credential_for(session: &str) -> SessionCredentialWrite {
        SessionCredentialWrite::new(
            CENTRAL_SESSION.parse().unwrap(),
            MACHINE.parse().unwrap(),
            ORG.into(),
            ENROLLMENT.into(),
            WORKSPACE.parse().unwrap(),
            StoredCredentialHarness::parse("claude").unwrap(),
            SERVICE.into(),
            ENDPOINT.into(),
            session.parse().unwrap(),
            vec![1, 2, 3],
        )
        .unwrap()
    }

    fn new(
        sessions: ProviderOperationStore,
        credentials: CredentialsStore,
        credential: SessionCredentialWrite,
    ) -> Self {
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

#[tokio::test]
async fn daemon_feed_tracks_interactive_credential_without_a_provider_record() {
    use super::{MACHINE_LOCAL_DATABASE, Open, Pair, machine, private_root, read_feed};
    use switchboard_router_broker::broker_wire::WorkspaceBindingBrokerEvent as Feed;

    let root = private_root();
    let mut pair = Pair::start(&root.path().join(MACHINE_LOCAL_DATABASE)).await;
    let sessions = ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
        .await
        .unwrap();
    let mut credentials =
        CredentialsStore::open_in_directory_with_clock(root.path(), pair.clock.as_ref())
            .await
            .unwrap();
    let credential = BindingStores::credential_for("interactive");
    credentials
        .save_session_credential(&credential, 20)
        .await
        .unwrap();
    let stores = BindingStores::new(sessions, credentials, credential);
    let directory = stores.directory.clone();
    let hub = pair.bindings.clone();
    let shutdown = pair.shutdown.child_token();
    pair.tasks.spawn(async move {
        hub.run(directory, shutdown).await;
        Ok(())
    });
    pair.bindings.wait_for_fixture_publication().await;
    let mut socket = pair
        .connect(
            &pair.daemon,
            Open::SubscribeSessionWorkspaceBindings {
                protocol_version: 1,
                machine_id: machine(),
            },
        )
        .await;
    let Feed::SnapshotChunk {
        broker_epoch,
        revision,
        chunk_index: 0,
        last: true,
        bindings,
    } = read_feed(&mut socket).await.unwrap()
    else {
        panic!("expected a complete binding snapshot");
    };
    let mut expected = Binding {
        session_id: "interactive".into(),
        ..BindingStores::registered_binding()
    };
    assert_eq!(bindings, [expected.clone()]);

    stores.advance_attachment().await;
    expected.attachment_generation = 2;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 1,
            binding: expected.clone(),
        }
    );
    stores.withdraw().await;
    expected.workspace_id = None;
    assert_eq!(
        read_feed::<Feed>(&mut socket).await.unwrap(),
        Feed::BindingChanged {
            broker_epoch,
            revision: revision + 2,
            binding: expected,
        }
    );
    drop(socket);
    pair.stop().await;
}
