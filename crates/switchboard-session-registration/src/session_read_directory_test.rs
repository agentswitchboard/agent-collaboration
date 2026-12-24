//! The read directory over a real provider session store and a real credentials store.

use std::{future::Future, sync::Mutex as StdMutex, task::Poll};

use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use serde_json::json;
use switchboard_credentials_store::{SessionCredentialWrite, StoredCredentialHarness};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderSessionBinding,
    ProviderSessionRecord, ProviderSessionResumeInputs, StoredHarness, StoredSessionKind,
};

use super::*;

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const ENDPOINT: &str = "claude-local";
const MACHINE: &str = "019abcde-f001-7a23-8b45-6789abcdef21";
const ORG: &str = "019abcde-f001-7a23-8b45-6789abcdef22";
const ENROLLMENT: &str = "019abcde-f001-7a23-8b45-6789abcdef23";
const WORKSPACE: &str = "019abcde-f001-7a23-8b45-6789abcdef24";

/// The Host's live sessions, as a test sets them.
#[derive(Default)]
struct SetLiveSessions(StdMutex<Vec<SessionRef>>);

impl LiveSessions for SetLiveSessions {
    fn is_running(&self, target: &SessionRef) -> bool {
        self.0.lock().expect("live").contains(target)
    }
}

struct Rig {
    directory: StoredSessionReadDirectory,
    sessions: Arc<Mutex<ProviderOperationStore>>,
    credentials: Arc<Mutex<CredentialsStore>>,
    live: Arc<SetLiveSessions>,
    _root: tempfile::TempDir,
}

impl Rig {
    async fn open() -> Self {
        let root = tempfile::tempdir().expect("root");
        let sessions = Arc::new(Mutex::new(
            ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
                .await
                .expect("session store"),
        ));
        let credentials = Arc::new(Mutex::new(
            CredentialsStore::open_in_directory(root.path())
                .await
                .expect("credentials store"),
        ));
        let live = Arc::new(SetLiveSessions::default());
        let directory = StoredSessionReadDirectory::new(
            Arc::clone(&sessions),
            Arc::clone(&credentials),
            live.clone(),
        );
        Self {
            directory,
            sessions,
            credentials,
            live,
            _root: root,
        }
    }

    async fn record(&self, session_id: &str) -> SessionRef {
        let registered = (session_id == "in-workspace").then_some(StoredHarness::Claude);
        self.record_at_endpoint(session_id, ENDPOINT, registered)
            .await
    }

    fn provider_record(session_id: &str, endpoint: &str) -> ProviderSessionRecord {
        let target: SessionRef = serde_json::from_value(json!({
            "endpoint": { "endpointId": endpoint, "serviceId": SERVICE },
            "sessionId": session_id,
        }))
        .expect("target");
        let authority: ProviderIdentity =
            serde_json::from_value(json!({"humanId": "fixture-owner"})).expect("identity");
        ProviderSessionRecord {
            antigravity_account_id: None,
            target,
            working_directory: "/fixture/project".to_owned().try_into().expect("dir"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: authority.clone(),
            approver: authority,
            updated_at_ms: 10,
            resume: ProviderSessionResumeInputs::default(),
        }
    }

    async fn record_launch(
        &self,
        record: &ProviderSessionRecord,
        agent_program: StoredHarness,
    ) -> ProviderRegistrationAttachment {
        let attachment = ProviderRegistrationAttachment {
            machine_id: MACHINE.parse().unwrap(),
            organization_id: ORG.parse().unwrap(),
            enrollment_id: ENROLLMENT.parse().unwrap(),
            workspace_id: WORKSPACE.parse().unwrap(),
        };
        self.sessions
            .lock()
            .await
            .record_provider_launch(
                record,
                &attachment,
                &ProviderRegistrationLaunch {
                    agent_program,
                    session_kind: StoredSessionKind::Ordinary {},
                    creator: ProviderRegistrationCreator::RouterOperator,
                },
            )
            .await
            .unwrap();
        attachment
    }

    async fn record_at_endpoint(
        &self,
        session_id: &str,
        endpoint: &str,
        registered: Option<StoredHarness>,
    ) -> SessionRef {
        let record = Self::provider_record(session_id, endpoint);
        if let Some(agent_program) = registered {
            let attachment = self.record_launch(&record, agent_program).await;
            self.sessions
                .lock()
                .await
                .save_provider_registration(
                    &record.target,
                    &attachment,
                    &ProviderSessionBinding::new(
                        "019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap(),
                    ),
                    20,
                )
                .await
                .unwrap();
        } else {
            self.sessions
                .lock()
                .await
                .record_session(&record)
                .await
                .expect("recorded");
        }
        record.target
    }

    async fn bind_to_workspace(&self, session_id: &str, attachment_generation: i64) {
        self.save_credential(
            session_id,
            attachment_generation,
            ENDPOINT,
            StoredCredentialHarness::Claude,
        )
        .await;
    }

    async fn save_credential(
        &self,
        session_id: &str,
        attachment_generation: i64,
        endpoint: &str,
        harness: StoredCredentialHarness,
    ) {
        let write = credential_write(
            "019abcde-f001-7a23-8b45-6789abcdef25",
            session_id,
            endpoint,
            harness,
        )
        .with_attachment_generation(attachment_generation)
        .expect("generation");
        self.credentials
            .lock()
            .await
            .save_session_credential(&write, 1_000)
            .await
            .expect("saved");
    }

    async fn workspaces(&self) -> Vec<RegisteredWorkspace> {
        self.directory
            .registered_workspaces(&MACHINE.parse().unwrap(), ORG)
            .await
            .unwrap()
    }
}

fn credential_write(
    central: &str,
    session: &str,
    endpoint: &str,
    harness: StoredCredentialHarness,
) -> SessionCredentialWrite {
    SessionCredentialWrite::new(
        central.parse().unwrap(),
        MACHINE.parse().unwrap(),
        ORG.to_owned(),
        ENROLLMENT.to_owned(),
        WORKSPACE.parse().unwrap(),
        harness,
        SERVICE.to_owned(),
        endpoint.to_owned(),
        read_id(session),
        vec![1, 2, 3],
    )
    .unwrap()
}

fn read_id(text: &str) -> SessionId {
    text.parse().expect("session id")
}

#[tokio::test]
async fn interactive_log_address_and_lease_follow_the_credential_and_live_session() {
    let rig = Rig::open().await;
    let id = read_id("interactive");
    rig.bind_to_workspace(id.as_str(), 3).await;
    let entry = rig.directory.locate(&id).await.expect("interactive entry");
    assert_eq!(
        entry.log_key.as_str(),
        format!("{SERVICE}/{ENDPOINT}/interactive")
    );
    assert_eq!(entry.workspace_id, Some(WORKSPACE.parse().unwrap()));
    assert_eq!(entry.attachment_generation.get(), 3);
    assert!(!entry.running);
    assert_eq!(
        rig.directory.address_of(&entry.log_key).await,
        Some((id.clone(), AttachmentGeneration::try_from(3_u64).unwrap()))
    );
    assert!(rig.directory.saved_session(&id).await.is_none());
    let lease = rig
        .directory
        .hold_entry(&id, &entry)
        .await
        .expect("matching lease");
    assert!(rig.sessions.try_lock().is_err());
    assert!(rig.credentials.try_lock().is_err());
    drop(lease);
    let other_workspace = SessionDirectoryEntry {
        workspace_id: Some("019abcde-f001-7a23-8b45-6789abcdef27".parse().unwrap()),
        ..entry.clone()
    };
    assert!(
        rig.directory
            .hold_entry(&id, &other_workspace)
            .await
            .is_none()
    );

    let target = serde_json::from_value(json!({
        "endpoint": { "endpointId": ENDPOINT, "serviceId": SERVICE },
        "sessionId": "interactive",
    }))
    .unwrap();
    rig.live.0.lock().unwrap().push(target);
    let running = rig.directory.locate(&id).await.unwrap();
    assert!(running.running);
    assert!(rig.directory.hold_entry(&id, &entry).await.is_some());
    rig.live.0.lock().unwrap().clear();
    assert!(!rig.directory.locate(&id).await.unwrap().running);
    assert!(rig.directory.hold_entry(&id, &running).await.is_some());
}

#[tokio::test]
async fn interactive_binding_changes_leave_the_managed_workspace_visible() {
    let rig = Rig::open().await;
    rig.record("in-workspace").await;
    rig.bind_to_workspace("in-workspace", 3).await;
    let id = read_id("interactive");
    let write = credential_write(
        "019abcde-f001-7a23-8b45-6789abcdef26",
        id.as_str(),
        ENDPOINT,
        StoredCredentialHarness::Claude,
    );
    rig.credentials
        .lock()
        .await
        .save_session_credential(&write, 10)
        .await
        .unwrap();
    let rows = rig.workspaces().await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row.session_id == "in-workspace" && row.attachment_generation == 3)
    );
    let interactive = rows
        .iter()
        .find(|row| row.session_id == id.as_str())
        .unwrap();
    assert_eq!(interactive.service_id, SERVICE);
    assert_eq!(interactive.endpoint_id, ENDPOINT);
    assert_eq!(interactive.workspace_id.as_str(), WORKSPACE);
    assert_eq!(interactive.attachment_generation, 1);
    for (machine, org) in [(SERVICE, ORG), (MACHINE, SERVICE)] {
        assert!(
            rig.directory
                .registered_workspaces(&machine.parse().unwrap(), org)
                .await
                .unwrap()
                .is_empty()
        );
    }

    let first = rig.directory.locate(&id).await.unwrap();
    let next = write.with_attachment_generation(2).unwrap();
    rig.credentials
        .lock()
        .await
        .upsert_authorized_session_credential(&next, 20)
        .await
        .unwrap();
    assert!(rig.directory.hold_entry(&id, &first).await.is_none());
    let second = rig.directory.locate(&id).await.unwrap();
    assert_eq!(second.attachment_generation.get(), 2);
    assert!(rig.directory.hold_entry(&id, &second).await.is_some());
    assert!(
        rig.workspaces()
            .await
            .iter()
            .any(|row| row.session_id == id.as_str() && row.attachment_generation == 2)
    );
    assert!(
        rig.credentials
            .lock()
            .await
            .delete_session_credential_by_agent_session_id(&id)
            .await
            .unwrap()
    );
    assert!(rig.directory.locate(&id).await.is_none());
    assert!(rig.directory.hold_entry(&id, &second).await.is_none());
    assert!(rig.directory.address_of(&first.log_key).await.is_none());
    let remaining = rig.workspaces().await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].session_id, "in-workspace");
}

#[tokio::test]
async fn interactive_reads_require_the_current_enrollment_and_target() {
    let rig = Rig::open().await;
    let id = read_id("interactive");
    rig.bind_to_workspace(id.as_str(), 1).await;
    for (enrollment, endpoint, visible) in [
        (ENROLLMENT, ENDPOINT, true),
        (SERVICE, ENDPOINT, false),
        (ENROLLMENT, "codex-local", false),
    ] {
        rig.sessions
            .lock()
            .await
            .restrict_registered_reads(move |target, attachment| {
                attachment.enrollment_id.as_str() == enrollment
                    && String::from(target.session_id.clone()) == "interactive"
                    && String::from(target.endpoint.endpoint_id.clone()) == endpoint
                    && String::from(target.endpoint.service_id.clone()) == SERVICE
            });
        assert_eq!(rig.directory.locate(&id).await.is_some(), visible);
        assert_eq!(rig.workspaces().await.len(), usize::from(visible));
    }
}

#[tokio::test]
async fn invalid_interactive_generations_fail_closed_in_both_reads() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use switchboard_credentials_store::CREDENTIALS_DATABASE;

    let rig = Rig::open().await;
    let id = read_id("interactive");
    rig.bind_to_workspace(id.as_str(), i64::MAX).await;
    assert!(rig.directory.locate(&id).await.is_none());
    assert!(rig.workspaces().await.is_empty());

    // The write constructor refuses nonpositive generations. Corrupt the stored
    // row to exercise the decoder and the directory's store error path.
    let database = rig._root.path().join(CREDENTIALS_DATABASE);
    let mut connection =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(database))
            .await
            .unwrap();
    for generation in [0_i64, -1] {
        let changed = sqlx::query(
            "UPDATE session_credentials SET attachment_generation = ? WHERE agent_session_id = ?",
        )
        .bind(generation)
        .bind(id.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        assert!(rig.directory.locate(&id).await.is_none());
        assert!(
            rig.directory
                .registered_workspaces(&MACHINE.parse().unwrap(), ORG)
                .await
                .is_none()
        );
    }
}

#[tokio::test]
async fn malformed_interactive_endpoint_cannot_name_a_log_or_workspace() {
    let rig = Rig::open().await;
    rig.save_credential(
        "interactive",
        1,
        "bad/endpoint",
        StoredCredentialHarness::Claude,
    )
    .await;
    assert!(
        rig.directory
            .locate(&read_id("interactive"))
            .await
            .is_none()
    );
    assert!(rig.workspaces().await.is_empty());
}

#[tokio::test]
async fn ambiguous_provider_id_never_falls_back_to_the_credential() {
    let rig = Rig::open().await;
    rig.record("duplicate").await;
    rig.record_at_endpoint("duplicate", "codex-local", None)
        .await;
    rig.bind_to_workspace("duplicate", 1).await;
    assert!(rig.directory.locate(&read_id("duplicate")).await.is_none());
    assert!(rig.workspaces().await.is_empty());
}

#[tokio::test]
async fn launched_provider_with_credential_cannot_become_interactive() {
    let rig = Rig::open().await;
    let id = read_id("pending-registration");
    let record = Rig::provider_record(id.as_str(), ENDPOINT);
    rig.record_launch(&record, StoredHarness::Claude).await;
    rig.bind_to_workspace(id.as_str(), 1).await;

    assert!(rig.directory.locate(&id).await.is_none());
    assert!(rig.workspaces().await.is_empty());
}

#[tokio::test]
async fn ended_provider_with_credential_cannot_become_interactive() {
    use switchboard_session_store_contracts::ProviderSessionEnding;

    let rig = Rig::open().await;
    let id = read_id("in-workspace");
    let target = rig.record(id.as_str()).await;
    rig.bind_to_workspace(id.as_str(), 1).await;
    assert!(rig.directory.locate(&id).await.is_some());
    let mut sessions = rig.sessions.lock().await;
    let (_, attachment, central_session_id) = sessions
        .lookup_registered_scope(&id)
        .await
        .unwrap()
        .unwrap();
    assert!(
        sessions
            .settle_provider_registration(
                &target,
                &attachment,
                &ProviderSessionEnding::EnrollmentEnded { central_session_id },
                30,
            )
            .await
            .unwrap()
    );
    drop(sessions);
    assert!(rig.directory.locate(&id).await.is_none());
    assert!(rig.workspaces().await.is_empty());
}

#[tokio::test]
async fn registered_codex_session_is_readable_by_its_native_endpoint() {
    let rig = Rig::open().await;
    let id = read_id("native-codex-thread");
    let target = rig
        .record_at_endpoint(id.as_str(), "codex-local", Some(StoredHarness::Codex))
        .await;
    rig.save_credential(
        id.as_str(),
        2,
        "codex-local",
        StoredCredentialHarness::Codex,
    )
    .await;

    let saved = rig
        .directory
        .saved_session(&id)
        .await
        .expect("saved session");
    let located = rig.directory.locate(&id).await.expect("directory entry");

    assert_eq!(saved.target, target);
    assert_eq!(
        located.log_key.hub_session(),
        Some((SERVICE, "codex-local", id.as_str()))
    );
    assert_eq!(
        located.attachment_generation,
        AttachmentGeneration::try_from(2_u64).unwrap()
    );
    assert_eq!(
        located.workspace_id,
        Some("019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap())
    );
}

#[tokio::test]
async fn a_session_bound_to_no_workspace_is_on_the_first_attachment() {
    let rig = Rig::open().await;
    rig.record("local-only").await;
    let entry = rig.directory.locate(&read_id("local-only")).await;
    assert_eq!(
        entry,
        Some(SessionDirectoryEntry::for_hub_session(
            SERVICE,
            ENDPOINT,
            "local-only",
            AttachmentGeneration::INITIAL,
            false,
        ))
    );
    let log_key = entry.expect("entry").log_key;
    assert_eq!(log_key.as_str(), format!("{SERVICE}/{ENDPOINT}/local-only"));
    assert_eq!(
        rig.directory.address_of(&log_key).await,
        Some((read_id("local-only"), AttachmentGeneration::INITIAL))
    );
}

#[tokio::test]
async fn a_workspace_session_is_on_its_credentials_attachment_and_running_follows_the_host() {
    let rig = Rig::open().await;
    let target = rig.record("in-workspace").await;
    assert!(
        rig.directory
            .locate(&read_id("in-workspace"))
            .await
            .is_none()
    );
    rig.bind_to_workspace("in-workspace", 3).await;
    let generation = AttachmentGeneration::try_from(3_u64).expect("generation");
    let entry = rig
        .directory
        .locate(&read_id("in-workspace"))
        .await
        .expect("located");
    assert_eq!(entry.attachment_generation, generation);
    let machine = "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap();
    let rows = rig
        .directory
        .registered_workspaces(&machine, "019abcde-f001-7a23-8b45-6789abcdef22")
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(Some(&rows[0].workspace_id), entry.workspace_id.as_ref());
    assert_eq!(rows[0].attachment_generation, 3);
    let mut row = rig
        .credentials
        .lock()
        .await
        .lookup_session_credential_by_agent_session_id(&read_id("in-workspace"))
        .await
        .unwrap()
        .unwrap();
    let (_, attachment) = rig
        .sessions
        .lock()
        .await
        .lookup_registered_attachment(&read_id("in-workspace"))
        .await
        .unwrap()
        .unwrap();
    row.endpoint_id = "different".to_owned();
    assert!(!crate::attachment_matches_credential(
        &row,
        &target,
        &attachment
    ));
    assert!(!entry.running);
    rig.live.0.lock().expect("live").push(target);
    assert!(
        rig.directory
            .locate(&read_id("in-workspace"))
            .await
            .expect("located")
            .running
    );
    assert_eq!(
        rig.directory.address_of(&entry.log_key).await,
        Some((read_id("in-workspace"), generation))
    );
}

/// Nothing is found for an unknown session, for a log key that is not a hub session's, or for
/// one that names the session under another endpoint than the one that holds it.
#[tokio::test]
async fn unknown_sessions_and_foreign_log_keys_are_not_found() {
    let rig = Rig::open().await;
    rig.record("local-only").await;
    assert_eq!(rig.directory.locate(&read_id("no-such")).await, None);
    for key in [
        SessionLogKey::new("not-a-hub-key"),
        SessionLogKey::for_hub_session(SERVICE, "codex-local", "local-only"),
        SessionLogKey::for_hub_session(SERVICE, ENDPOINT, "no-such"),
    ] {
        assert_eq!(rig.directory.address_of(&key).await, None, "{key:?}");
    }
}

/// G10: a load starts a saved session from its own record: its endpoint, working directory
/// and requested policy; an unknown session has none.
#[tokio::test]
async fn a_saved_session_gives_the_record_a_load_starts_from() {
    let rig = Rig::open().await;
    let target = rig.record("local-only").await;
    let saved = rig
        .directory
        .saved_session(&read_id("local-only"))
        .await
        .expect("saved record");
    assert_eq!(saved.target, target);
    assert_eq!(String::from(saved.working_directory), "/fixture/project");
    assert_eq!(saved.requested_policy.access, RouterAccess::WriteRestricted);
    assert_eq!(rig.directory.saved_session(&read_id("no-such")).await, None);
}

#[tokio::test]
async fn credential_without_registered_provider_never_admits() {
    let rig = Rig::open().await;
    rig.record("unregistered").await;
    rig.bind_to_workspace("unregistered", 1).await;
    assert!(
        rig.directory
            .locate(&read_id("unregistered"))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn committed_endpoint_disagreement_and_withdrawal_hide_the_same_binding_from_both_readers() {
    let rig = Rig::open().await;
    let id = read_id("in-workspace");
    let machine = "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap();
    let org = "019abcde-f001-7a23-8b45-6789abcdef22";
    let BindingChanges {
        sessions: mut registrations,
        mut credentials,
        read_scope,
    } = rig.directory.subscribe_commits().await;
    rig.record(id.as_str()).await;
    assert!(registrations.has_changed().unwrap());
    registrations.borrow_and_update();
    assert_eq!(
        rig.sessions
            .lock()
            .await
            .list_registered_attachments()
            .await
            .unwrap()
            .len(),
        1
    );
    for (endpoint, visible) in [("codex-local", false), (ENDPOINT, true)] {
        rig.save_credential(id.as_str(), 2, endpoint, StoredCredentialHarness::Claude)
            .await;
        assert!(credentials.has_changed().unwrap());
        credentials.borrow_and_update();
        assert_eq!(rig.directory.locate(&id).await.is_some(), visible);
        assert_eq!(
            rig.directory
                .registered_workspaces(&machine, org)
                .await
                .unwrap()
                .len(),
            usize::from(visible)
        );
        assert!(
            rig.credentials
                .lock()
                .await
                .delete_session_credential_by_agent_session_id(&id)
                .await
                .unwrap()
        );
        assert!(credentials.has_changed().unwrap());
        credentials.borrow_and_update();
        assert!(rig.directory.locate(&id).await.is_none());
        assert!(
            rig.directory
                .registered_workspaces(&machine, org)
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert!(!registrations.has_changed().unwrap());
    assert!(!read_scope.has_changed().unwrap());
}

#[tokio::test]
async fn installing_read_scope_withdraws_a_binding_without_store_commits() {
    let rig = Rig::open().await;
    let id = read_id("in-workspace");
    rig.record(id.as_str()).await;
    rig.bind_to_workspace(id.as_str(), 1).await;
    let mut changes = rig.directory.binding_changes().await.unwrap();
    assert!(rig.directory.locate(&id).await.is_some());
    let previous = *changes.read_scope.borrow();

    rig.sessions
        .lock()
        .await
        .restrict_registered_reads(|_, _| false);

    assert!(!changes.sessions.has_changed().unwrap());
    assert!(!changes.credentials.has_changed().unwrap());
    assert!(
        changes.read_scope.has_changed().unwrap(),
        "install did not publish read scope"
    );
    {
        let wake = changes.changed();
        tokio::pin!(wake);
        let observed = std::future::poll_fn(|cx| Poll::Ready(wake.as_mut().poll(cx))).await;
        assert!(matches!(observed, Poll::Ready(Ok(()))));
    }
    assert_eq!(*changes.read_scope.borrow(), previous + 1);
    assert!(!changes.read_scope.has_changed().unwrap());
    assert!(rig.directory.locate(&id).await.is_none());
}
