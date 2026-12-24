//! Live Initial save resolution through the real Host and enrolled Central link.

use std::{path::Path, sync::Arc, time::Duration};

use central_storage::SqlValue;
use collaboration_central_conformance::session_link_scenarios::session_records;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationOperationFailureKind, ConversationOperationFailureStage,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, OperationId, PositiveSeconds, SessionRef,
};
use fleet_identity_protocol::{EndSessionTarget, RouterEndCause};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_message_system::{
    CloseReport, MessageSystemStatus,
    test_support::{EPOCH, EnrolledFixtureMac, KnownRecipient},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationState, ProviderSessionEnding, StoredEndCause, StoredSessionSettlement,
};

use super::reconnect::{
    assert_launched_and_hidden, start_admitted_fixture, start_dropped_end_reconnect_wire_tap,
    start_register_wire_tap,
};
use super::{HostConversationFixture, fixture_session_key_custody};

const RETRY: Duration = Duration::from_millis(100);

#[tokio::test]
async fn live_initial_keeps_its_committed_winner_after_a_failed_reopen() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let enrolled = enroll(&central, clock.clone()).await;
    let (address, wire) =
        start_register_wire_tap(upstream(&central), central.organization_id.as_str(), None).await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let root = tempfile::tempdir().unwrap();
    let host = HostConversationFixture::start(
        root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    let target = target(&host);
    {
        let mut store = host.store.lock().await;
        store.lose_next_registration_receipt_for_test();
        store.fail_next_registration_reopen_for_test();
    }
    let operation = start_admitted_fixture(&host, root.path()).await;
    let result = host.supervisor.wait(wait_for(operation));
    tokio::pin!(result);

    let retry_at = clock.monotonic_now().after(RETRY);
    tokio::select! {
        biased;
        early = &mut result => panic!("the live opening returned before its indeterminate save was resolved: {early:?}"),
        () = clock.not_due_check_now(retry_at) => {},
    }
    let binding = {
        let mut store = host.store.lock().await;
        assert_eq!(store.registration_reopens_for_test(), 1);
        let Some(ProviderRegistrationState::Registered { binding, .. }) =
            store.provider_registration_state(&target).await.unwrap()
        else {
            panic!("the owning store must already hold the winning binding");
        };
        binding
    };
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    clock.advance(RETRY).unwrap();
    let result = result.await.unwrap();
    assert!(
        matches!(result.output, ConversationOperationWaitOutput::Available {
        settlement: ConversationOperationSettlement::Created { target: published, .. },
    } if published == target)
    );
    {
        let mut store = host.store.lock().await;
        assert_eq!(store.registration_reopens_for_test(), 2);
        assert!(
            matches!(store.provider_registration_state(&target).await.unwrap(), Some(ProviderRegistrationState::Registered { binding: saved, .. }) if saved == binding)
        );
    }
    assert!(matches!(
        host.supervisor
            .owner_session_snapshot(&target)
            .unwrap()
            .lifecycle,
        provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live { .. }
    ));
    assert_central_row(
        &central,
        &target,
        binding.central_session_id.as_str(),
        "active",
    )
    .await;
    assert_one_provider_launch(root.path(), &target);
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let frames = wire.await.unwrap();
    assert_eq!(
        (
            frames.register_session,
            frames.initial_registers,
            frames.end_session
        ),
        (1, 1, 0)
    );
    central.close().await.unwrap();
}

#[tokio::test]
async fn live_initial_retries_end_after_the_first_central_settlement_reply_is_lost() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let enrolled = enroll(&central, clock.clone()).await;
    let (tap, committed_end, cut) =
        start_dropped_end_reconnect_wire_tap(upstream(&central), central.organization_id.as_str())
            .await;
    let mac = enrolled
        .start(
            tap.address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let original = mac.system.central_calls().registered_link().unwrap();
    let root = tempfile::tempdir().unwrap();
    let host = HostConversationFixture::start(
        root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    let target = target(&host);
    host.store
        .lock()
        .await
        .fail_next_registration_save_for_test();
    let operation = start_admitted_fixture(&host, root.path()).await;
    let result = host.supervisor.wait(wait_for(operation));
    tokio::pin!(result);

    let committed = committed_end.await.unwrap();
    assert_eq!(
        committed.address.machine_id,
        original.enrollment().machine_id
    );
    assert_eq!(
        committed.address.session_id.as_str(),
        String::from(target.session_id.clone())
    );
    assert_central_row(&central, &target, committed.central_id.as_str(), "ended").await;
    assert_launched_and_hidden(&host, &target).await;
    let backoff = Duration::from_secs(1);
    let reconnect_at = clock.monotonic_now().after(backoff);
    cut.send(()).unwrap();
    let old = tap.old_carrier_closed.await.unwrap();
    assert_eq!(
        (old.register_session, old.initial_registers, old.end_session),
        (1, 1, 1)
    );
    let mut status = mac.system.status();
    status
        .wait_for(|sample| sample.status == MessageSystemStatus::Connecting)
        .await
        .unwrap();
    assert!(mac.system.central_calls().registered_link().is_err());
    tokio::select! {
        biased;
        early = &mut result => panic!("the live opening returned with its End still unresolved: {early:?}"),
        () = clock.not_due_check_now(clock.monotonic_now().after(RETRY)) => {},
    }
    assert_launched_and_hidden(&host, &target).await;
    clock.not_due_check_now(reconnect_at).await;
    clock.advance(backoff).unwrap();
    tap.second_registered.await.unwrap();
    let end = tap.replacement_end.await.unwrap();
    assert_eq!(
        end.target,
        EndSessionTarget::CentralId {
            session_id: committed.central_id.clone(),
            attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
        }
    );
    assert_eq!(end.cause, RouterEndCause::GivenUp {});
    let replacement = mac.system.central_calls().registered_link().unwrap();
    assert_ne!(replacement, original);
    assert_eq!(replacement.enrollment(), original.enrollment());

    let Err(failure) = result.await else {
        panic!("the failed save must settle as a failure after End");
    };
    assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(failure.stage, ConversationOperationFailureStage::Settlement);
    assert!(String::from(failure.message).contains("could not save the session registration"));
    let Some(ProviderRegistrationState::Ended {
        ending:
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement,
            },
        ..
    }) = host
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await
        .unwrap()
    else {
        panic!("the replacement carrier must settle the owning local row");
    };
    assert_eq!(central_session_id, committed.central_id);
    assert!(matches!(
        &settlement,
        StoredSessionSettlement::Ended {
            cause: StoredEndCause::GivenUp {},
            ..
        }
    ));
    assert_eq!(
        serde_json::to_value(settlement).unwrap(),
        serde_json::to_value(&committed.settlement).unwrap()
    );
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    assert_central_row(&central, &target, committed.central_id.as_str(), "ended").await;
    assert_one_provider_launch(root.path(), &target);
    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let (_, fresh) = tap.counts.await.unwrap();
    assert_eq!(
        (
            fresh.register_session,
            fresh.initial_registers,
            fresh.end_session
        ),
        (0, 0, 1)
    );
    central.close().await.unwrap();
}

#[tokio::test]
async fn live_initial_ends_registered_session_when_verify_saved_finds_missing_credentials_row() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let enrolled = enroll(&central, clock.clone()).await;
    let (address, wire) =
        start_register_wire_tap(upstream(&central), central.organization_id.as_str(), None).await;
    let mac = enrolled
        .start(
            address,
            clock.clone(),
            Arc::new(KnownRecipient(enrolled.address.session_id.clone())),
            None,
        )
        .await;
    let root = tempfile::tempdir().unwrap();
    let host = HostConversationFixture::start(
        root.path(),
        &mac.system,
        clock.clone(),
        fixture_session_key_custody(enrolled.root()),
    )
    .await;
    let target = target(&host);
    {
        let mut store = host.store.lock().await;
        store.lose_next_registration_receipt_for_test();
        store.fail_next_registration_reopen_for_test();
    }
    let operation = start_admitted_fixture(&host, root.path()).await;
    let result = host.supervisor.wait(wait_for(operation));
    tokio::pin!(result);

    let retry_at = clock.monotonic_now().after(RETRY);
    tokio::select! {
        biased;
        early = &mut result => panic!("live opening returned before VerifySaved resolved: {early:?}"),
        () = clock.not_due_check_now(retry_at) => {},
    }
    let binding = {
        let mut store = host.store.lock().await;
        assert_eq!(store.registration_reopens_for_test(), 1);
        let Some(ProviderRegistrationState::Registered { binding, .. }) =
            store.provider_registration_state(&target).await.unwrap()
        else {
            panic!(
                "provider-operations.sqlite must already hold Registered before credentials removal"
            );
        };
        binding
    };

    // Remove the matching credentials.sqlite row so VerifySaved sees SaveDisposition::Committed
    // alongside a missing credential and must End both Central and the local Registered row.
    let mut creds = switchboard_credentials_store::CredentialsStore::open_in_directory(root.path())
        .await
        .unwrap();
    assert!(
        creds
            .delete_session_credential(&binding.central_session_id)
            .await
            .unwrap()
    );
    creds.close().await.unwrap();

    clock.advance(RETRY).unwrap();
    let Err(failure) = result.await else {
        panic!("missing credentials row during live VerifySaved must fail and end the session");
    };
    assert_eq!(failure.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(failure.stage, ConversationOperationFailureStage::Settlement);

    let Some(ProviderRegistrationState::Ended {
        ending:
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement:
                    StoredSessionSettlement::Ended {
                        cause: StoredEndCause::GivenUp {},
                        ..
                    },
            },
        ..
    }) = host
        .store
        .lock()
        .await
        .provider_registration_state(&target)
        .await
        .unwrap()
    else {
        panic!("local Registered row must be settled to Ended after live VerifySaved End");
    };
    assert_eq!(central_session_id, binding.central_session_id);
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    assert_central_row(
        &central,
        &target,
        binding.central_session_id.as_str(),
        "ended",
    )
    .await;

    host.supervisor.shutdown().await.unwrap();
    assert_eq!(mac.system.close().await, CloseReport::Closed);
    let frames = wire.await.unwrap();
    assert_eq!(
        (
            frames.register_session,
            frames.initial_registers,
            frames.end_session
        ),
        (1, 1, 1)
    );
    central.close().await.unwrap();
}

async fn enroll(central: &MachineLinkFixture, clock: Arc<ManualClock>) -> EnrolledFixtureMac {
    let enrolled = EnrolledFixtureMac::enroll(
        central.root_path(),
        "live-save-resolution",
        clock,
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, token) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cf73")
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(token).unwrap(),
            )
        },
    )
    .await;
    central
        .allow_session_workspace(enrolled.address.machine_id.as_str())
        .await
        .unwrap();
    enrolled
}

fn upstream(central: &MachineLinkFixture) -> String {
    central
        .url(central.organization_id.as_str())
        .replacen("http://", "ws://", 1)
}

fn target(host: &HostConversationFixture) -> SessionRef {
    SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: "fixture-session-1".to_owned().try_into().unwrap(),
    }
}

fn wait_for(operation_id: OperationId) -> ConversationOperationWaitRequest {
    ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: PositiveSeconds::try_from(30).unwrap(),
    }
}

async fn assert_central_row(
    central: &MachineLinkFixture,
    target: &SessionRef,
    id: &str,
    state: &str,
) {
    let owner = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let rows = owner
        .runtime()
        .statement_host()
        .read(session_records())
        .await
        .unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![
            SqlValue::Text(id.to_owned()),
            SqlValue::Text(state.to_owned()),
            SqlValue::Text(String::from(target.session_id.clone()))
        ]]
    );
}

fn assert_one_provider_launch(root: &Path, target: &SessionRef) {
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("provider.json")).unwrap()).unwrap();
    let [session] = receipt["sessions"].as_array().unwrap().as_slice() else {
        panic!("the original provider session must be launched exactly once");
    };
    assert_eq!(
        session["sessionId"],
        String::from(target.session_id.clone())
    );
}
