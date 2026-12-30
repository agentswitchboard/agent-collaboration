//! Observe the real machine-link exchanges while controlling one Register answer.

use std::{path::Path, sync::Arc, time::Duration};

use central_storage::SqlValue;
use collaboration_central_conformance::session_link_scenarios::{
    SESSION_WORKSPACE, session_records,
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCreateRequest, ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, PositiveSeconds, ProviderIdentity,
    ProviderOperationStage, ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess,
    SessionRef,
};
use fleet_identity_protocol::{EndSessionTarget, RouterEndCause};
use router_clock::{ClockNow, ManualClock};
use switchboard_machine_enrollment::SecretValue;
use switchboard_message_system::{
    CloseReport, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};

use switchboard_session_registration::{OperatorWorkspaceSelection, ProviderStartAuthority};

use super::super::permission_fixture::{
    assert_fixture_healthy, assert_no_retained_permission, assert_provisional_permission_refused,
    provisional_permission_provider, reject_fixture_mismatch,
};
use super::{HostConversationFixture, fixture_session_key_custody};

#[path = "provider_conversation_wire_tap_test.rs"]
mod wire_tap;

use wire_tap::start_reconnecting_register_wire_tap;
pub(in crate::external_provider_supervisor::provider_conversation_backend) use wire_tap::{
    RegisterReplyHold, start_cut_before_register_wire_tap, start_dropped_end_reconnect_wire_tap,
    start_register_wire_tap, startup_recovery_tap,
};

#[tokio::test]
async fn lost_initial_register_reply_retires_its_carrier_and_ends_on_the_replacement() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-lost-register-reply",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf03")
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
    let (hold_replacement, replacement_answer, release_replacement) = RegisterReplyHold::new();
    let (tap, first_commit) = start_reconnecting_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
        hold_replacement,
    )
    .await;
    let mac = enrolled
        .start(
            tap.address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let host = HostConversationFixture::start(
        enrolled.root(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    let original_link = mac.system.central_calls().registered_link().unwrap();
    let registrar = host
        .supervisor
        .services
        .central_start_admission
        .get()
        .unwrap();
    let mut end_wait = registrar.observe_end_link_wait_for_test();
    let operation_id = start_admitted_fixture(&host, enrolled.root()).await;

    let result = host.supervisor.wait(ConversationOperationWaitRequest {
        operation_id: operation_id.clone(),
        timeout_seconds: PositiveSeconds::try_from(60).unwrap(),
    });
    tokio::pin!(result);
    let committed = tokio::select! {
        biased;
        dropped = first_commit => dropped.unwrap(),
        early = &mut result => panic!("create settled before the committed Register reply was dropped: {early:?}"),
    };
    assert_eq!(committed.address.machine_id, enrolled.address.machine_id);
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: committed.address.session_id.to_string().try_into().unwrap(),
    };
    let central_runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let central_store = central_runtime.runtime().statement_host();
    let committed_rows = central_store.read(session_records()).await.unwrap();
    let expected_row = |phase: &str| {
        vec![vec![
            SqlValue::Text(committed.central_id.to_string()),
            SqlValue::Text(phase.to_owned()),
            SqlValue::Text(committed.address.session_id.to_string()),
        ]]
    };
    assert_eq!(committed_rows.rows, expected_row("active"));
    {
        let mut store = host.store.lock().await;
        assert!(matches!(
            store.provider_registration_state(&target).await.unwrap(),
            Some(ProviderRegistrationState::Launched { .. })
        ));
        assert!(store.session_record(&target).await.unwrap().is_none());
    }

    let register_budget = Duration::from_secs(15);
    clock
        .not_due_check_now(clock.monotonic_now().after(register_budget))
        .await;
    clock.advance(register_budget).unwrap();
    let retired_carrier = tokio::select! {
        biased;
        retired = tap.old_carrier_closed => retired.unwrap(),
        early = &mut result => panic!("create settled before the original carrier retired: {early:?}"),
    };
    assert_eq!(
        (
            retired_carrier.register_session,
            retired_carrier.end_session
        ),
        (1, 0)
    );
    let retry_backoff = Duration::from_secs(1);
    clock
        .not_due_check_now(clock.monotonic_now().after(retry_backoff))
        .await;
    // Jump over the old cleanup budget before the replacement begins its own
    // run registration. Central's real replacement answer is then held at the tap.
    clock.advance(register_budget + retry_backoff).unwrap();
    tokio::select! {
        biased;
        early = &mut result => panic!("create settled while the replacement carrier was still unavailable: {early:?}"),
        answer = replacement_answer => answer.unwrap(),
    }
    // The original carrier may already have been excluded before the tap
    // saw the replacement. Only this session's End decision is evidence.
    tokio::select! {
        biased;
        early = &mut result => panic!("create settled after the cleanup budget with the replacement answer still held: {early:?}"),
        observed = end_wait.changed() => observed.unwrap(),
    }
    assert_eq!(end_wait.borrow().as_ref(), Some(&target));
    assert_eq!(registrar.end_calls_for_test(), 0);
    assert!(mac.system.central_calls().registered_link().is_err());
    assert_launched_and_hidden(&host, &target).await;
    let pending = host
        .store
        .lock()
        .await
        .inspect(&operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(pending.stage, ProviderOperationStage::Terminal);
    assert_eq!(
        central_store.read(session_records()).await.unwrap().rows,
        expected_row("active")
    );
    release_replacement.send(()).unwrap();
    tokio::select! {
        biased;
        registered = tap.second_registered => registered.unwrap(),
        early = &mut result => panic!("create settled before the replacement carrier registered: {early:?}"),
    }
    let end = tokio::select! {
        biased;
        request = tap.replacement_end => request.unwrap(),
        early = &mut result => panic!("create settled before the replacement End reached Central: {early:?}"),
    };
    let replacement = mac.system.central_calls().registered_link().unwrap();
    assert_ne!(replacement, original_link);
    assert_eq!(replacement.enrollment(), original_link.enrollment());
    assert!(
        matches!(end.target, EndSessionTarget::Address { agent_session_id }
        if agent_session_id == committed.address.session_id)
    );
    assert!(matches!(end.cause, RouterEndCause::GivenUp {}));

    let Err(failure) = result.await else {
        panic!("a lost Register reply must not settle create as successful")
    };
    assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(failure.stage, ConversationOperationFailureStage::Settlement);
    assert!(failure.target.is_none());
    assert!(String::from(failure.message).contains("may have received"));
    {
        let mut store = host.store.lock().await;
        assert!(
            matches!(store.provider_registration_state(&target).await.unwrap(),
            Some(ProviderRegistrationState::Ended { ending: ProviderSessionEnding::Settled {
                central_session_id, settlement: StoredSessionSettlement::Ended { cause: StoredEndCause::GivenUp {}, .. },
            }, .. }) if central_session_id == committed.central_id)
        );
        assert!(store.session_record(&target).await.unwrap().is_none());
        let operation = store.inspect(&operation_id).await.unwrap().unwrap();
        assert_eq!(operation.stage, ProviderOperationStage::Terminal);
        assert!(operation.target.is_none());
    }
    assert_eq!(
        central_store.read(session_records()).await.unwrap().rows,
        expected_row("ended")
    );
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let (first, second) = tap.counts.await.unwrap();
    assert_eq!(
        (
            first.register_run,
            first.register_session,
            first.end_session
        ),
        (1, 1, 0)
    );
    assert_eq!(
        (
            second.register_run,
            second.register_session,
            second.end_session
        ),
        (1, 0, 1)
    );
    let receipt: ScriptedProviderReceipt =
        serde_json::from_slice(&std::fs::read(enrolled.root().join("provider.json")).unwrap())
            .unwrap();
    let [started] = receipt.sessions.as_slice() else {
        panic!("the fixture must start exactly one session")
    };
    assert_eq!(started.session_id, committed.address.session_id.as_str());
    central.close().await.unwrap();
}

#[tokio::test]
async fn provisionally_launched_start_sends_one_initial_on_replacement_after_before_send_loss() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let central_ref = &central;
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "host-before-register-loss",
        clock.clone(),
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central_ref
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf04")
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
    let (tap, cut_old) = start_cut_before_register_wire_tap(
        central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
        central.organization_id.as_str(),
    )
    .await;
    let mac = enrolled
        .start(
            tap.address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let host_root = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .unwrap();
    let release_permission =
        tokio::net::UnixListener::bind(host_root.path().join("ask.sock")).unwrap();
    let host = HostConversationFixture::start_with_launch(
        host_root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
        provisional_permission_provider(host_root.path()),
    )
    .await;
    let port = mac.system.central_calls();
    let original_link = port.registered_link().unwrap();
    let (launched, release_initial) = host
        .supervisor
        .services
        .central_start_admission
        .get()
        .unwrap()
        .hold_before_initial_register_for_test();
    let operation_id = start_admitted_fixture(&host, host_root.path()).await;
    let result = host.supervisor.wait(ConversationOperationWaitRequest {
        operation_id: operation_id.clone(),
        timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
    });
    tokio::pin!(result);
    tokio::select! {
        biased;
        paused = launched => paused.unwrap(),
        early = &mut result => panic!("start settled before Launched was committed: {early:?}"),
        () = reject_fixture_mismatch(host_root.path()) => unreachable!("fixture mismatch panics"),
    }
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: "fixture-session-1".to_owned().try_into().unwrap(),
    };
    let central_runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let central_store = central_runtime.runtime().statement_host();
    assert!(
        central_store
            .read(session_records())
            .await
            .unwrap()
            .rows
            .is_empty()
    );
    assert_launched_and_hidden(&host, &target).await;

    cut_old.send(()).unwrap();
    let old = tap.old_carrier_closed.await.unwrap();
    assert_eq!(
        (old.register_run, old.register_session, old.end_session),
        (1, 0, 0)
    );
    let mut status = mac.system.status();
    status
        .wait_for(|sample| sample.status == MessageSystemStatus::Connecting)
        .await
        .unwrap();
    assert!(port.registered_link().is_err());
    release_initial.send(()).unwrap();
    assert_launched_and_hidden(&host, &target).await;
    assert!(
        central_store
            .read(session_records())
            .await
            .unwrap()
            .rows
            .is_empty()
    );

    let retry_backoff = Duration::from_secs(1);
    clock
        .not_due_check_now(clock.monotonic_now().after(retry_backoff))
        .await;
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&host.supervisor, &target.endpoint)
            .expect("the accepted provider remains connected while Central's carrier is down");
    assert_provisional_permission_refused(host_root.path(), &release_permission, &runtime).await;
    assert!(port.registered_link().is_err());
    assert_launched_and_hidden(&host, &target).await;
    assert_no_retained_permission(
        &std::fs::read(host_root.path().join("provider.sqlite")).unwrap(),
    );
    assert_no_retained_permission(
        &std::fs::read(host_root.path().join("provider.sqlite-wal")).unwrap(),
    );
    clock.advance(retry_backoff).unwrap();
    tokio::select! {
        biased;
        registered = tap.second_registered => registered.unwrap(),
        early = &mut result => panic!("start settled before the replacement carrier registered: {early:?}"),
    }
    let settlement = result.await.unwrap();
    assert_eq!(settlement.operation.stage, ProviderOperationStage::Terminal);
    assert!(
        matches!(&settlement.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target: published, .. },
    } if published == &target)
    );
    assert_no_retained_permission(&serde_json::to_vec(&settlement).unwrap());
    assert_eq!(runtime.permission_observation().request_count, 0);
    assert_eq!(runtime.active_approval_count(), 0);
    let replacement = port.registered_link().unwrap();
    assert_ne!(replacement, original_link);
    assert_eq!(replacement.enrollment(), original_link.enrollment());
    let binding = {
        let mut store = host.store.lock().await;
        let Some(ProviderRegistrationState::Registered { binding, .. }) =
            store.provider_registration_state(&target).await.unwrap()
        else {
            panic!("the original provisional row must now have a registered binding")
        };
        assert!(store.session_record(&target).await.unwrap().is_some());
        binding
    };
    let mut credentials =
        switchboard_credentials_store::CredentialsStore::open_in_directory(host_root.path())
            .await
            .unwrap();
    let stored_cred = credentials
        .lookup_session_credential_by_central_id(&binding.central_session_id)
        .await
        .unwrap()
        .expect("registered session credential must exist in credentials.sqlite");
    assert!(!stored_cred.sealed_secret().is_empty());
    credentials.close().await.unwrap();
    assert!(host.supervisor.owner_session_snapshot(&target).is_some());
    assert_eq!(
        central_store.read(session_records()).await.unwrap().rows,
        vec![vec![
            SqlValue::Text(binding.central_session_id.to_string()),
            SqlValue::Text("active".to_owned()),
            SqlValue::Text(String::from(target.session_id.clone())),
        ]]
    );
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let (first, second) = tap.counts.await.unwrap();
    assert_eq!(
        (
            first.register_run,
            first.register_session,
            first.end_session
        ),
        (1, 0, 0)
    );
    assert_eq!(
        (
            second.register_run,
            second.register_session,
            second.initial_registers,
            second.end_session
        ),
        (1, 1, 1, 0)
    );
    assert_fixture_healthy(host_root.path());
    let creation_receipt =
        std::fs::read_to_string(host_root.path().join("provider-creation.jsonl")).unwrap();
    let mut requests = creation_receipt.lines();
    let started: serde_json::Value = serde_json::from_str(requests.next().unwrap()).unwrap();
    assert_eq!(started["method"], "session/new");
    assert!(
        requests.next().is_none(),
        "the fixture must see exactly one session/new"
    );
    central.close().await.unwrap();
}

pub(super) async fn assert_launched_and_hidden(
    host: &HostConversationFixture,
    target: &SessionRef,
) {
    let mut store = host.store.lock().await;
    assert!(matches!(
        store.provider_registration_state(target).await.unwrap(),
        Some(ProviderRegistrationState::Launched { .. })
    ));
    assert!(store.session_record(target).await.unwrap().is_none());
    assert!(host.supervisor.owner_session_snapshot(target).is_none());
}

pub(super) async fn start_admitted_fixture(
    host: &HostConversationFixture,
    root: &Path,
) -> OperationId {
    let operation_id = OperationId::generate();
    let operator = ProviderIdentity::Human {
        human_id: "fixture-owner".to_owned().try_into().unwrap(),
    };
    let request = ConversationCreateRequest {
        session_kind: None,
        operation_id: operation_id.clone(),
        endpoint: host.binding.endpoint.clone(),
        generation: None,
        working_directory: root.display().to_string().try_into().unwrap(),
        created_by: operator.clone(),
        approver: operator,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("plan".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),

        target_machine_id: None,
        full_access_approval_id: None,
    };
    let admitted_start = host
        .supervisor
        .services
        .central_start_admission
        .get()
        .unwrap()
        .admit_fixture_start(
            request,
            ProviderStartAuthority::Operator {
                workspace: OperatorWorkspaceSelection::Named(SESSION_WORKSPACE.parse().unwrap()),
            },
        )
        .unwrap_or_else(|error| {
            panic!("the fixture's exact admission failed: {}", error.message())
        });
    host.supervisor
        .create_admitted(admitted_start)
        .await
        .unwrap();
    operation_id
}

#[derive(serde::Deserialize)]
struct ScriptedProviderReceipt {
    sessions: Vec<ScriptedProviderSession>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptedProviderSession {
    session_id: String,
}
