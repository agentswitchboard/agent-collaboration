//! Exercise the Host startup path for a confirmed session whose Keychain item disappeared.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use central_link_protocol::{
    approval_rpc::{ApprovalServiceTarget, ListApprovalsForSessionRpc},
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use codex_router_secret_store::{
    data_key_custody::{KeychainAccess, KeychainAccessError, KeychainDataKeyCustody},
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess, SessionRef};
use fleet_identity_protocol::{
    EndSessionTarget, HarnessKind, RegisterFleetSession, RegisterFleetSessionReply, RegisterMode,
    RouterEndCause, SessionCreator, SessionKind,
};
use router_clock::{ManualClock, RuntimeClock};
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_machine_enrollment::SecretValue;
use switchboard_message_system::{
    CentralWorkOutcome, CloseReport, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderRegistrationState, ProviderSessionBinding, ProviderSessionEnding,
    ProviderSessionRecord, StoredEndCause, StoredSessionSettlement,
};
use tokio::sync::oneshot;

use super::tests::{
    HostConversationFixture, fixture_session_key_custody, start_cut_before_register_wire_tap,
    start_register_wire_tap,
};

#[path = "managed_startup_reconnect_test.rs"]
mod startup_reconnect;

#[tokio::test]
async fn host_ends_a_confirmed_session_when_its_existing_keychain_item_is_missing() {
    exercise_missing_session_key(MissingKeyCarrier::StaysConnected).await;
}

#[tokio::test]
async fn host_keeps_a_missing_key_binding_hidden_until_end_on_the_reconnected_carrier() {
    exercise_missing_session_key(MissingKeyCarrier::DisconnectsDuringRead).await;
}

enum MissingKeyCarrier {
    StaysConnected,
    DisconnectsDuringRead,
}

async fn exercise_missing_session_key(carrier: MissingKeyCarrier) {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let mut central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-missing-session-key",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf62")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    let upstream = central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1);
    let (dial, steady_wire, mut reconnect_wire, _manual_cut) = match carrier {
        MissingKeyCarrier::StaysConnected => {
            let (dial, wire) =
                start_register_wire_tap(upstream, central.organization_id.as_str(), None).await;
            (dial, Some(wire), None, None)
        }
        MissingKeyCarrier::DisconnectsDuringRead => {
            let (tap, cut) =
                start_cut_before_register_wire_tap(upstream, central.organization_id.as_str())
                    .await;
            (tap.address.clone(), None, Some(tap), Some(cut))
        }
    };
    let mac = enrolled
        .start(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let calls = mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let workspace: workspace_ids::WorkspaceId = SESSION_WORKSPACE.parse().unwrap();
    let agent_id = "confirmed-before-keychain-item-disappeared";
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        secret,
    }) = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            RegisterFleetSession {
                agent_session_id: agent_id.parse().unwrap(),
                workspace_id: Some(workspace.clone()),
                agent_program: HarnessKind::Claude,
                session_kind: SessionKind::Ordinary {},
                creator: SessionCreator::RouterOperator {},
                mode: RegisterMode::Initial {},
                title: None,
                working_folder: None,
                summary: None,
            },
            deadline,
        )
        .await
    else {
        panic!("the fixture's prior Register must commit on real Central")
    };
    assert_eq!(address.machine_id, enrollment.machine_id);
    assert_eq!(address.session_id.as_str(), agent_id);

    let authentication = calls
        .call_on::<ListApprovalsForSessionRpc>(
            &link,
            ApprovalServiceTarget {
                organization_id: enrollment.organization_id.clone(),
            },
            serde_json::from_value(serde_json::json!({
                "sessionId": &central_session_id,
                "secret": &secret,
                "input": {"cursor": null},
            }))
            .unwrap(),
            deadline,
        )
        .await;
    assert!(matches!(authentication, CentralWorkOutcome::Answered(_)));

    let host_root = tempfile::tempdir().unwrap();
    let database = host_root.path().join("provider.sqlite");
    let mut endpoint = super::super::tests::binding().endpoint;
    endpoint.endpoint_id = "claude-local".to_owned().try_into().unwrap();
    let target = SessionRef {
        endpoint,
        session_id: agent_id.to_owned().try_into().unwrap(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: workspace,
    };
    let context = SessionSecretContext::new(
        enrollment.machine_id.as_str(),
        enrollment.enrollment_id.as_str(),
        agent_id,
        central_session_id.as_str(),
    )
    .unwrap();
    let original_custody = fixture_session_key_custody(enrolled.root());
    let sealer = SessionSecretSealer::load(&original_custody).await.unwrap();
    let sealed = sealer
        .seal(
            &context,
            &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
        )
        .unwrap();
    let binding = ProviderSessionBinding::new(central_session_id.clone());
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .unwrap();
    let credential_write = switchboard_credentials_store::SessionCredentialWrite::new(
        central_session_id.clone(),
        attachment.machine_id.clone(),
        attachment.organization_id.as_str().to_owned(),
        attachment.enrollment_id.as_str().to_owned(),
        attachment.workspace_id.clone(),
        switchboard_credentials_store::StoredCredentialHarness::Claude,
        String::from(target.endpoint.service_id.clone()),
        String::from(target.endpoint.endpoint_id.clone()),
        agent_id.to_owned().try_into().unwrap(),
        sealed,
    )
    .unwrap();
    credentials
        .save_session_credential(&credential_write, clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    credentials.close().await.unwrap();
    let actor: ProviderIdentity =
        serde_json::from_value(serde_json::json!({"humanId": "prior-admitted-operator"})).unwrap();
    let mut before_restart = ProviderOperationStore::open(&database).await.unwrap();
    before_restart
        .record_provider_launch(
            &ProviderSessionRecord {
                desired_state: Default::default(),
                antigravity_account_id: None,
                target: target.clone(),
                working_directory: host_root.path().display().to_string().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: actor.clone(),
                approver: actor,
                updated_at_ms: clock.utc_now().timestamp_millis(),
                resume: Default::default(),
            },
            &attachment,
            &ProviderRegistrationLaunch {
                central_grant_origin: false,
                agent_program: switchboard_session_store_contracts::StoredHarness::Claude,
                session_kind: switchboard_session_store_contracts::StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        )
        .await
        .unwrap();
    before_restart
        .save_provider_registration(
            &target,
            &attachment,
            &binding,
            clock.utc_now().timestamp_millis(),
        )
        .await
        .unwrap();
    before_restart.close().await.unwrap();
    drop(sealer);
    drop(secret);

    let expected_active = vec![vec![
        SqlValue::Text(central_session_id.as_str().to_owned()),
        SqlValue::Text(enrollment.machine_id.as_str().to_owned()),
        SqlValue::Text(enrollment.enrollment_id.as_str().to_owned()),
        SqlValue::Text(agent_id.to_owned()),
        SqlValue::Text("active".into()),
        SqlValue::Text("confirmed".into()),
        SqlValue::Null,
        SqlValue::Null,
    ]];
    assert_eq!(read_central_session_rows(&central).await, expected_active);

    let (entered, read_entered) = oneshot::channel();
    let (release_read, released) = oneshot::channel();
    let missing = Arc::new(MissingSessionKey {
        first_read: Mutex::new(
            reconnect_wire
                .is_some()
                .then_some(HeldKeyRead { entered, released }),
        ),
        ..Default::default()
    });
    let host = HostConversationFixture::start(
        host_root.path(),
        &mac.system,
        clock.clone(),
        KeychainDataKeyCustody::with_keychain(enrolled.root().join("secrets"), missing.clone()),
    )
    .await;
    let mut committed = host.store.lock().await.subscribe_commits();
    assert_eq!(
        host.store
            .lock()
            .await
            .provider_registration_state(&target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered {
            attachment: attachment.clone(),
            binding
        }),
    );
    host.supervisor
        .start_central_registration_reconciliation(mac.system.status())
        .await;

    if let Some(tap) = reconnect_wire.as_mut() {
        tokio::time::timeout(Duration::from_secs(10), read_entered)
            .await
            .expect("startup must test custody while the original carrier is available")
            .unwrap();
        assert_eq!(calls.registered_link().unwrap(), link);
        assert!(matches!(
            host.store
                .lock()
                .await
                .provider_registration_state(&target)
                .await
                .unwrap(),
            Some(ProviderRegistrationState::Registered { .. })
        ));
        assert!(
            host.store
                .lock()
                .await
                .session_record(&target)
                .await
                .unwrap()
                .is_none(),
            "startup must withhold the row until custody validates"
        );

        central.interrupt_link().await.unwrap();
        let old_frames = tokio::time::timeout(Duration::from_secs(10), &mut tap.old_carrier_closed)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(old_frames.register_run, 1);
        assert_eq!(old_frames.register_session, 1);
        assert_eq!(old_frames.initial_registers, 1);
        assert_eq!(old_frames.end_session, 0);
        let mut status = mac.system.status();
        tokio::time::timeout(
            Duration::from_secs(10),
            status.wait_for(|observation| observation.status != MessageSystemStatus::Connected),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(calls.registered_link().is_err());
        release_read.send(()).unwrap();
        assert_eq!(read_central_session_rows(&central).await, expected_active);

        resume_central_after_backoff(&mut central, &clock).await;
        tokio::time::timeout(Duration::from_secs(10), &mut tap.second_registered)
            .await
            .unwrap()
            .unwrap();
        let fresh_link = tokio::time::timeout(
            Duration::from_secs(10),
            calls.next_registered_link(Some(&link)),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_ne!(fresh_link, link);
        assert_eq!(fresh_link.enrollment(), enrollment);
        assert!(
            host.store
                .lock()
                .await
                .session_record(&target)
                .await
                .unwrap()
                .is_none()
        );
        let end = tokio::time::timeout(Duration::from_secs(10), &mut tap.replacement_end)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            end.target,
            EndSessionTarget::CentralId {
                session_id: central_session_id.clone(),
                attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
            }
        );
        assert_eq!(end.cause, RouterEndCause::GivenUp {});
    }

    let expected_ended_at = clock
        .utc_now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let expected_local = ProviderRegistrationState::Ended {
        attachment,
        ending: ProviderSessionEnding::Settled {
            central_session_id,
            settlement: StoredSessionSettlement::Ended {
                cause: StoredEndCause::GivenUp {},
                time: expected_ended_at.clone().try_into().unwrap(),
            },
        },
    };
    // A store commit, driven by the real End answer, is the positive signal.
    // The outer watchdog only bounds failure of the fixture.
    let local = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(state @ ProviderRegistrationState::Ended { .. }) = host
                .store
                .lock()
                .await
                .provider_registration_state(&target)
                .await
                .unwrap()
            {
                break state;
            }
            committed.changed().await.unwrap();
        }
    })
    .await
    .expect("startup must settle the confirmed session with the missing key");
    assert_eq!(local, expected_local);
    assert!(
        host.store
            .lock()
            .await
            .session_record(&target)
            .await
            .unwrap()
            .is_none()
    );

    host.supervisor.shutdown().await.unwrap();
    drop(host);
    assert!(
        missing.reads.load(Ordering::SeqCst) > 0,
        "Host must attempt to load the missing key"
    );
    assert_eq!(missing.additions.load(Ordering::SeqCst), 0);
    assert!(
        !host_root.path().join("provider.json").exists(),
        "startup sent a provider session request"
    );

    let mut reopened = ProviderOperationStore::open(&database).await.unwrap();
    assert_eq!(
        reopened.provider_registration_state(&target).await.unwrap(),
        Some(expected_local)
    );
    reopened.close().await.unwrap();
    let mut sqlite = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&database)
            .read_only(true),
    )
    .await
    .unwrap();
    let retained: (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), (SELECT COUNT(*) FROM pragma_table_info('provider_session_records') WHERE name='central_secret_sealed'), (SELECT COUNT(*) FROM provider_operations) FROM provider_session_records",
    ).fetch_one(&mut sqlite).await.unwrap();
    assert_eq!(
        retained,
        (1, 0, 0),
        "only the ended row should survive and no secret column exists"
    );
    sqlite.close().await.unwrap();
    let mut creds =
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .unwrap();
    assert!(
        creds.list_session_credentials().await.unwrap().is_empty(),
        "ended session secret must be removed from credentials.sqlite"
    );
    creds.close().await.unwrap();

    assert_eq!(mac.system.close().await, CloseReport::Closed);
    if let Some(tap) = reconnect_wire {
        let (_, replacement) = tap.counts.await.unwrap();
        assert_eq!(replacement.register_run, 1);
        assert_eq!(replacement.register_session, 0);
        assert_eq!(replacement.end_session, 1);
        assert_eq!(replacement.ended_since, 0);
    } else {
        let frames = steady_wire.unwrap().await.unwrap();
        assert_eq!(frames.register_run, 1);
        assert_eq!(
            frames.register_session, 1,
            "only the prior Register crossed the link"
        );
        assert_eq!(
            frames.end_session, 1,
            "Host startup must send End exactly once"
        );
        assert_eq!(frames.ended_since, 0);
    }

    let mut expected_central = expected_active;
    let row = expected_central.first_mut().unwrap();
    row.truncate(4);
    row.extend([
        SqlValue::Text("ended".into()),
        SqlValue::Text("confirmed".into()),
        SqlValue::Text("given_up".into()),
        SqlValue::Text(expected_ended_at),
    ]);
    central.restart_host().await.unwrap();
    assert_eq!(read_central_session_rows(&central).await, expected_central);
    central.close().await.unwrap();
}

async fn resume_central_after_backoff(central: &mut MachineLinkFixture, clock: &ManualClock) {
    let retry = Duration::from_secs(1);
    let next_dial = clock.monotonic_now().after(retry);
    tokio::time::timeout(Duration::from_secs(10), clock.not_due_check_now(next_dial))
        .await
        .expect("the disconnected driver must own the reconnect backoff");
    central.resume_link().await.unwrap();
    clock.advance(retry).unwrap();
}

async fn read_central_session_rows(central: &MachineLinkFixture) -> Vec<Vec<SqlValue>> {
    central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT central_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,session_state,secret_binding_state,settled_cause,settled_at FROM actor_machine_sessions ORDER BY central_session_id",
            args: Vec::new(),
        })
        .await
        .unwrap()
        .rows
}

#[derive(Default)]
struct MissingSessionKey {
    reads: AtomicUsize,
    additions: AtomicUsize,
    first_read: Mutex<Option<HeldKeyRead>>,
}

struct HeldKeyRead {
    entered: oneshot::Sender<()>,
    released: oneshot::Receiver<()>,
}

impl KeychainAccess for MissingSessionKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let hold = self
            .first_read
            .lock()
            .map_err(|_| KeychainAccessError::Unavailable)?
            .take();
        if let Some(held) = hold {
            held.entered
                .send(())
                .map_err(|_| KeychainAccessError::Unavailable)?;
            held.released
                .blocking_recv()
                .map_err(|_| KeychainAccessError::Unavailable)?;
        }
        Ok(None)
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        self.additions.fetch_add(1, Ordering::SeqCst);
        Err(KeychainAccessError::Unavailable)
    }
}
