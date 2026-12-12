//! The read directory over a real provider session store and a real credentials store.

use std::sync::Mutex as StdMutex;

use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use serde_json::json;
use switchboard_credentials_store::{SessionCredentialWrite, StoredCredentialHarness};
use switchboard_session_store::{ProviderSessionRecord, ProviderSessionResumeInputs};

use super::*;

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";
const ENDPOINT: &str = "claude-local";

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
        let target: SessionRef = serde_json::from_value(json!({
            "endpoint": { "endpointId": ENDPOINT, "serviceId": SERVICE },
            "sessionId": session_id,
        }))
        .expect("target");
        let authority: ProviderIdentity =
            serde_json::from_value(json!({"humanId": "fixture-owner"})).expect("identity");
        self.sessions
            .lock()
            .await
            .record_session(&ProviderSessionRecord {
                antigravity_account_id: None,
                target: target.clone(),
                working_directory: "/fixture/project".to_owned().try_into().expect("dir"),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: authority.clone(),
                approver: authority,
                updated_at_ms: 10,
                resume: ProviderSessionResumeInputs::default(),
            })
            .await
            .expect("recorded");
        target
    }

    async fn bind_to_workspace(&self, session_id: &str, attachment_generation: i64) {
        let write = SessionCredentialWrite::new(
            "019abcde-f001-7a23-8b45-6789abcdef25"
                .parse()
                .expect("central id"),
            "019abcde-f001-7a23-8b45-6789abcdef21"
                .parse()
                .expect("machine"),
            "019abcde-f001-7a23-8b45-6789abcdef22".to_owned(),
            "019abcde-f001-7a23-8b45-6789abcdef23".to_owned(),
            "019abcde-f001-7a23-8b45-6789abcdef24"
                .parse()
                .expect("workspace"),
            StoredCredentialHarness::parse("claude").expect("harness"),
            SERVICE.to_owned(),
            ENDPOINT.to_owned(),
            session_id.parse().expect("session id"),
            vec![1, 2, 3],
        )
        .expect("write")
        .with_attachment_generation(attachment_generation)
        .expect("generation");
        self.credentials
            .lock()
            .await
            .save_session_credential(&write, 1_000)
            .await
            .expect("saved");
    }
}

fn read_id(text: &str) -> SessionId {
    text.parse().expect("session id")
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
    rig.bind_to_workspace("in-workspace", 3).await;
    let generation = AttachmentGeneration::try_from(3_u64).expect("generation");
    let entry = rig
        .directory
        .locate(&read_id("in-workspace"))
        .await
        .expect("located");
    assert_eq!(entry.attachment_generation, generation);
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
