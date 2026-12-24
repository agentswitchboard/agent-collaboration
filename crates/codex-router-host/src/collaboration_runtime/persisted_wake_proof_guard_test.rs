//! Observe the registrar's Wake guards through the real SQLite, custody and enrolled link.

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use central_storage::{SqlValue, Statement};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_message_system::{
    MessageSystemStatus,
    test_support::{KnownRecipient, RunningFixtureMac},
    wake_tool_port::{
        AdmittedLocalSession, LocalSessionCentralProof, LocalSessionProofProvider, WakeToolRefusal,
    },
};
use switchboard_session_registration::{ProviderSessionRegistration, WakeSessionProof};
use switchboard_session_store::{ProviderOperationStore, ProviderOperationStoreError};
use switchboard_session_store_contracts::ProviderSessionEnding;
use tokio::sync::Mutex;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::{
    CentralSessionId, DialAddress, EndpointRef, KeyMode, KeychainDataKeyCustody, ProviderKind,
    ProviderRegistrationAttachment, ProviderRegistrationState, SESSION, SessionKeychain,
    SessionRef, enroll_wake_mac, provider_session, register_and_persist,
};

struct ProofFixture {
    central: MachineLinkFixture,
    mac: RunningFixtureMac,
    clock: Arc<ManualClock>,
    target: SessionRef,
    address: AdmittedLocalSession,
    central_id: CentralSessionId,
    store: Arc<Mutex<ProviderOperationStore>>,
    registrar: Arc<ProviderSessionRegistration>,
    keychain: Arc<SessionKeychain>,
    database: PathBuf,
    credentials_database: PathBuf,
    stop: CancellationToken,
    tasks: TaskTracker,
    _parent: tempfile::TempDir,
}

impl ProofFixture {
    async fn new() -> Self {
        let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let parent = tempfile::tempdir_in("/tmp").unwrap();
        let enrolled = enroll_wake_mac(&central, parent.path(), clock.clone()).await;
        let link = DialAddress::test_loopback(
            &central
                .url(central.organization_id.as_str())
                .replacen("http://", "ws://", 1),
        )
        .unwrap();
        let address =
            AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
                machine_id: enrolled.address.machine_id.clone(),
                session_id: SESSION.parse().unwrap(),
            });
        let mac = enrolled
            .start(
                link,
                clock.clone(),
                Arc::new(KnownRecipient(address.address().session_id.clone())),
                None,
            )
            .await;
        let root = enrolled.root();
        let target = SessionRef {
            endpoint: EndpointRef {
                service_id: collaboration_runtime::load_service_identity(root).unwrap(),
                endpoint_id: ProviderKind::ClaudeCode
                    .canonical_endpoint_id()
                    .to_owned()
                    .try_into()
                    .unwrap(),
            },
            session_id: SESSION.to_owned().try_into().unwrap(),
        };
        let session = provider_session(root, target.clone(), &clock);
        let keychain = Arc::new(SessionKeychain::default());
        let custody = KeychainDataKeyCustody::with_keychain(root.join("secrets"), keychain.clone());
        let central_id = register_and_persist(
            root,
            mac.system.central_calls(),
            clock.as_ref(),
            &custody,
            &session,
        )
        .await;
        let database = root.join("provider-operations.sqlite");
        let credentials_database = root.join(switchboard_credentials_store::CREDENTIALS_DATABASE);
        let store = Arc::new(Mutex::new(
            ProviderOperationStore::open(&database).await.unwrap(),
        ));
        let credentials = Arc::new(Mutex::new(
            switchboard_credentials_store::CredentialsStore::open(&credentials_database)
                .await
                .unwrap(),
        ));
        let registrar = Arc::new(ProviderSessionRegistration::new(
            mac.system.central_calls(),
            custody,
            store.clone(),
            credentials,
            clock.clone(),
            None,
        ));
        Self {
            central,
            mac,
            clock,
            target,
            address,
            central_id,
            store,
            registrar,
            keychain,
            database,
            credentials_database,
            stop: CancellationToken::new(),
            tasks: TaskTracker::new(),
            _parent: parent,
        }
    }

    async fn begin_startup_recovery(&self) {
        assert!(
            self.registrar
                .start_reconciliation(
                    self.mac.system.status(),
                    self.stop.clone(),
                    &self.tasks,
                    |error| panic!("unexpected snapshot retry failure: {error:?}"),
                    |_| async {},
                )
                .await
                .is_ok()
        );
    }

    async fn ready(&self) {
        loop {
            if self
                .store
                .lock()
                .await
                .session_record(&self.target)
                .await
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
        let proof = self.lookup().await.unwrap().unwrap();
        assert_eq!(proof.central_session_id, self.central_id);
    }

    async fn lookup(&self) -> Result<Option<LocalSessionCentralProof>, WakeToolRefusal> {
        self.registrar.proof_for(&self.address).await
    }

    fn start_lookup(
        &self,
    ) -> tokio::task::JoinHandle<Result<Option<LocalSessionCentralProof>, WakeToolRefusal>> {
        let registrar = self.registrar.clone();
        let address = self.address.clone();
        tokio::spawn(async move { registrar.proof_for(&address).await })
    }

    async fn state(&self) -> ProviderRegistrationState {
        self.store
            .lock()
            .await
            .provider_registration_state(&self.target)
            .await
            .unwrap()
            .unwrap()
    }

    async fn connection(&self) -> SqliteConnection {
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&self.database))
            .await
            .unwrap()
    }

    async fn central_lifecycle(&self) -> Vec<Vec<SqlValue>> {
        self.central.host.central(&self.central.organization_id).await.unwrap().runtime().statement_host()
            .read(Statement {
                sql: "SELECT session_state,settled_cause FROM actor_machine_sessions WHERE central_session_id=?",
                args: vec![SqlValue::Text(self.central_id.as_str().to_owned())],
            })
            .await.unwrap().rows
    }

    async fn close(self) {
        self.stop.cancel();
        self.tasks.close();
        self.tasks.wait().await;
        assert_eq!(
            self.mac.system.close().await,
            switchboard_message_system::CloseReport::Closed
        );
        self.central.close().await.unwrap();
    }
}

fn assert_deferred(
    result: Result<Option<LocalSessionCentralProof>, WakeToolRefusal>,
    expected: &str,
) {
    assert!(
        matches!(result, Err(WakeToolRefusal::NoCentralLink)),
        "{expected}: {result:?}"
    );
}

#[tokio::test]
async fn registered_wake_proof_distinguishes_pending_owner_scope_and_startup_custody() {
    let fixture = Box::pin(ProofFixture::new()).await;
    let owner = Arc::new(OnceLock::new());
    let deferred = WakeSessionProof::new(Arc::downgrade(&owner));
    assert_deferred(
        deferred.proof_for(&fixture.address).await,
        "live registrar slot is still initializing",
    );
    drop(owner);
    assert_deferred(
        deferred.proof_for(&fixture.address).await,
        "a retired registrar keeps the Wake retryable, never unadmitted",
    );
    let reads_before_scope = fixture.keychain.reads();
    assert_deferred(
        fixture.lookup().await,
        "registered row exists before read scope",
    );
    assert_eq!(
        fixture.keychain.reads(),
        reads_before_scope,
        "no scope must not read the key"
    );
    let (entered, release) = fixture.keychain.hold_next_read();
    fixture.begin_startup_recovery().await;
    entered.await.unwrap();
    let reads_during_startup = fixture.keychain.reads();
    assert_deferred(fixture.lookup().await, "startup still withholds the row");
    assert_eq!(
        fixture.keychain.reads(),
        reads_during_startup,
        "only startup validation may read the key"
    );
    release.send(()).unwrap();
    fixture.ready().await;
    fixture.close().await;
}

#[tokio::test]
async fn registered_wake_proof_rejects_unusable_keys_without_lifecycle_effects() {
    let fixture = Box::pin(ProofFixture::new()).await;
    fixture.begin_startup_recovery().await;
    fixture.ready().await;
    let saved = fixture.state().await;
    let central = fixture.central_lifecycle().await;
    assert_eq!(central.len(), 1);
    fixture.keychain.set(KeyMode::Missing);
    assert!(
        matches!(fixture.lookup().await, Ok(None)),
        "missing key is definitive"
    );
    assert_eq!(
        fixture.state().await,
        saved,
        "proof lookup must not settle the session"
    );
    assert_eq!(
        fixture.keychain.additions(),
        0,
        "proof must not mint a missing key"
    );
    fixture.keychain.set(KeyMode::Wrong);
    assert!(
        matches!(fixture.lookup().await, Ok(None)),
        "ciphertext must authenticate"
    );
    assert_eq!(fixture.state().await, saved);
    fixture.keychain.set(KeyMode::Unavailable);
    assert_deferred(
        fixture.lookup().await,
        "temporary Keychain failure must defer",
    );
    assert_eq!(fixture.state().await, saved);
    assert_eq!(fixture.keychain.additions(), 0);
    assert_eq!(fixture.central_lifecycle().await, central);
    fixture.keychain.set(KeyMode::Available);
    fixture.ready().await;
    fixture.close().await;
}

#[tokio::test]
async fn registered_wake_proof_rejects_stale_attachment_and_sanitizes_store_failures() {
    let fixture = Box::pin(ProofFixture::new()).await;
    fixture.begin_startup_recovery().await;
    fixture.ready().await;
    let ProviderRegistrationState::Registered { attachment, .. } = fixture.state().await else {
        panic!("fixture must have a registered row");
    };
    let reads = fixture.keychain.reads();
    let mut db = fixture.connection().await;
    for (expected, wrong) in [
        (
            "stale enrollment must be definitive",
            ProviderRegistrationAttachment {
                enrollment_id: "019f0000-0000-7000-8000-00000000cd41".parse().unwrap(),
                ..attachment.clone()
            },
        ),
        (
            "different organization must be definitive",
            ProviderRegistrationAttachment {
                organization_id: "019f0000-0000-7000-8000-00000000cd42".parse().unwrap(),
                ..attachment.clone()
            },
        ),
    ] {
        set_attachment(&mut db, &wrong).await;
        assert!(
            fixture
                .lookup()
                .await
                .unwrap_or_else(|_| panic!("{expected}"))
                .is_none(),
            "{expected}"
        );
        assert_eq!(
            fixture.keychain.reads(),
            reads,
            "{expected} before reading the key"
        );
    }
    set_attachment(&mut db, &attachment).await;
    sqlx::query(
        "UPDATE provider_session_records SET target_endpoint_id=? WHERE target_session_id=?",
    )
    .bind("fixture-unknown-provider")
    .bind(SESSION)
    .execute(&mut db)
    .await
    .unwrap();
    let result = fixture
        .store
        .lock()
        .await
        .lookup_provider_registration(&fixture.address.address().session_id)
        .await;
    assert!(
        matches!(result, Err(ProviderOperationStoreError::InvalidRecord)),
        "noncanonical endpoint must fail actual row decode"
    );
    assert!(
        matches!(fixture.lookup().await, Ok(None)),
        "invalid row details must not reach the Wake caller"
    );
    assert_eq!(fixture.keychain.reads(), reads);
    sqlx::query(
        "ALTER TABLE provider_session_records RENAME TO fixture_held_provider_session_records",
    )
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(
        fixture.lookup().await.unwrap_err(),
        WakeToolRefusal::TransportUnavailable,
        "store failure must be sanitized"
    );
    sqlx::query(
        "ALTER TABLE fixture_held_provider_session_records RENAME TO provider_session_records",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();
    fixture.close().await;
}

async fn set_attachment(db: &mut SqliteConnection, attachment: &ProviderRegistrationAttachment) {
    assert_eq!(
        sqlx::query("UPDATE provider_session_records SET registration_attachment_json=? WHERE target_session_id=?")
            .bind(serde_json::to_string(attachment).unwrap()).bind(SESSION).execute(db).await.unwrap().rows_affected(),
        1
    );
}

#[tokio::test]
async fn registered_wake_proof_rechecks_the_exact_row_after_key_custody() {
    let fixture = Box::pin(ProofFixture::new()).await;
    fixture.begin_startup_recovery().await;
    fixture.ready().await;
    let ProviderRegistrationState::Registered { attachment, .. } = fixture.state().await else {
        panic!("fixture must have a registered row");
    };
    let (entered, release) = fixture.keychain.hold_next_read();
    let lookup = fixture.start_lookup();
    entered.await.unwrap();
    assert!(
        fixture
            .store
            .lock()
            .await
            .settle_provider_registration(
                &fixture.target,
                &attachment,
                &ProviderSessionEnding::EnrollmentEnded {
                    central_session_id: fixture.central_id.clone()
                },
                fixture.clock.utc_now().timestamp_millis(),
            )
            .await
            .unwrap()
    );
    release.send(()).unwrap();
    assert!(
        lookup.await.unwrap().unwrap().is_none(),
        "proof must recheck the row ended during custody"
    );
    assert!(matches!(
        fixture.state().await,
        ProviderRegistrationState::Ended { .. }
    ));
    fixture.close().await;
}

#[tokio::test]
async fn registered_wake_proof_rejects_replaced_binding_after_key_custody() {
    let fixture = Box::pin(ProofFixture::new()).await;
    fixture.begin_startup_recovery().await;
    fixture.ready().await;
    let ProviderRegistrationState::Registered { binding, .. } = fixture.state().await else {
        panic!("fixture must have a registered binding");
    };
    let original_sealed = fixture
        .registrar
        .credentials_store()
        .lock()
        .await
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("fixture credential")
        .sealed_secret()
        .to_vec();
    let (entered, release) = fixture.keychain.hold_next_read();
    let lookup = fixture.start_lookup();
    entered.await.unwrap();

    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(&fixture.credentials_database),
    )
    .await
    .unwrap();
    let replace_binding = "UPDATE session_credentials SET secret_sealed=? WHERE agent_session_id=?";
    sqlx::query(replace_binding)
        .bind([9_u8].as_slice())
        .bind(SESSION)
        .execute(&mut db)
        .await
        .unwrap();
    release.send(()).unwrap();
    assert!(
        lookup.await.unwrap().unwrap().is_none(),
        "proof must reject a replaced binding after custody"
    );

    sqlx::query(replace_binding)
        .bind(original_sealed.as_slice())
        .bind(SESSION)
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    fixture.ready().await;
    fixture.close().await;
}

#[tokio::test]
async fn registered_wake_proof_defers_same_enrollment_reconnection_during_key_custody() {
    let mut fixture = Box::pin(ProofFixture::new()).await;
    fixture.begin_startup_recovery().await;
    fixture.ready().await;
    let calls = fixture.mac.system.central_calls();
    let original = calls.registered_link().unwrap();
    let (entered, release) = fixture.keychain.hold_next_read();
    let lookup = fixture.start_lookup();
    entered.await.unwrap();

    fixture.central.interrupt_link().await.unwrap();
    drop(
        fixture
            .mac
            .system
            .status()
            .wait_for(|state| state.status != MessageSystemStatus::Connected)
            .await
            .unwrap(),
    );
    assert_deferred(fixture.lookup().await, "link outage must defer");
    let retry = Duration::from_secs(1);
    let next_dial = fixture.clock.monotonic_now().after(retry);
    fixture.clock.not_due_check_now(next_dial).await;
    fixture.central.resume_link().await.unwrap();
    fixture.clock.advance(retry).unwrap();
    let replacement = calls
        .next_registered_link(Some(&original))
        .await
        .unwrap()
        .unwrap();
    assert_ne!(replacement, original);
    assert_eq!(replacement.enrollment(), original.enrollment());

    release.send(()).unwrap();
    assert_deferred(
        lookup.await.unwrap(),
        "same enrollment with a replaced carrier must defer",
    );
    fixture.ready().await;
    fixture.close().await;
}

#[path = "startup_scan_retry_test.rs"]
mod startup_recovery;
