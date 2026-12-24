//! Deterministic proofs for `REV-01a` (committed close emits `RunClosed` / `SessionClosed`
//! BEFORE generic retirement and BEFORE `Store(RecordTerminal)` completes) and `REV-01b`
//! (`Loading` run gets a run-keyed binding from owner lifecycle and closing while `Loading`
//! retires it with zero stale bindings left behind).

use super::*;
use approval_request_protocol::{
    ApprovalOffer, DecidedBy, DeliverEndingReply, DeliverEndingRequest, Ending, Label,
    OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime, ProviderAnswer,
    Title,
};
use provider_session_machines::{
    session_lifecycle_machine::{CloseAttempt, LoadAttempt, RestoreVia, SessionLifecycle},
    session_owner::{RunAttempt, SessionOwnerCommand},
};
use std::num::NonZeroU64;
use std::sync::PoisonError;
use switchboard_approval_ports::{
    ApprovalCustodyPort, ApprovalScope, ApprovalTurnId, ProviderAskOffer,
};
use switchboard_session_store::store_fixture::StoreFixture;
use tokio::sync::{Notify, oneshot};
use workspace_ids::RequestId;

#[path = "session_owner_registry_approval_fixture.rs"]
mod fixture;

use fixture::{BarrierClosePorts, build_custody_and_bindings};

#[tokio::test]
async fn committed_close_emits_session_closed_before_retirement_and_pending_record_terminal() {
    let store_fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = store_fixture
        .record_session("rev01a-pending-terminal")
        .await;
    let session_id = String::from(target.session_id.clone());
    let timeline = Arc::new(Mutex::new(Vec::<String>::new()));

    let rig = build_custody_and_bindings(store_fixture.clock.clone(), Arc::clone(&timeline))
        .expect("custody setup");
    let registry = SessionOwnerRegistry::new(
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            store_fixture.store,
        )),
        store_fixture.clock,
        NonZeroUsize::new(8).expect("cap"),
        NonZeroUsize::new(8).expect("cap"),
    );
    registry.install_approval_binding_hook(Arc::new(
        crate::session_authority_adapters::ApprovalHooks(rig.bindings),
    ));

    let (launch, _lane) = registry
        .get_or_insert(target, ConnectionEpoch(Uuid::from_u128(101)))
        .launch
        .expect("fresh launch");
    let address = launch.owner.address;
    let handle = launch.owner.handle.clone();

    let (record_terminal_tx, record_terminal_rx) = oneshot::channel::<()>();
    let release_record_terminal = Arc::new(Notify::new());
    let (close_finished_tx, close_finished_rx) = oneshot::channel::<()>();
    let stop = CancellationToken::new();
    let worker = tokio::spawn(launch.task.run(
        BarrierClosePorts {
            timeline: Arc::clone(&timeline),
            hold_restore_wire: false,
            restore_wire_seen: None,
            close_record_terminal_seen: Some(record_terminal_tx),
            release_close_record_terminal: Arc::clone(&release_record_terminal),
            close_finished_tx: Some(close_finished_tx),
        },
        stop.clone(),
    ));

    handle
        .try_submit(
            address,
            SessionOwnerCommand::Restore {
                attempt: LoadAttempt(Uuid::from_u128(102)),
                via: RestoreVia::Load,
            },
        )
        .expect("submit restore")
        .await
        .expect("restore ack")
        .expect("restore accepted");

    let mut snapshots = handle.snapshots();
    let live_gen = loop {
        if let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle {
            break generation;
        }
        snapshots.changed().await.expect("snapshot update");
    };

    let binding = rig
        .harness
        .binding_for(&session_id)
        .expect("active run binding registered");
    let offer = ProviderAskOffer::ProviderApproval {
        offer: ApprovalOffer {
            title: Title::new("Pending close approval").expect("title"),
            description: None,
            subject: None,
            options: OfferedOptions::new(vec![OfferedOption {
                id: OfferedOptionId::new(1).expect("id"),
                label: Label::new("Allow").expect("label"),
                effect: OptionEffect::Allow,
                lasts: OptionLifetime::ThisRequest {},
            }])
            .expect("options"),
        },
    };
    let scope = ApprovalScope::from_admitted_turn(
        binding,
        NonZeroU64::new(live_gen.number()).expect("gen"),
        ApprovalTurnId::parse("01900000-0000-7000-8000-00000000bb06").expect("turn"),
    );
    let nonce = RequestId::try_from("01900000-0000-7000-8000-00000000bb07".to_owned())
        .expect("request nonce");
    let ask = rig.harness_values.admitted_ask(scope, nonce, offer);
    rig.harness.register_wait(
        session_id.clone(),
        (address.incarnation, live_gen),
        ask.waiting_request().clone(),
    );
    rig.custody.admit_ask(ask);
    let raised = rig
        .link
        .raises
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .first()
        .cloned()
        .expect("Raise dispatched to link");

    handle
        .try_submit(
            address,
            SessionOwnerCommand::Close {
                generation: live_gen,
                attempt: CloseAttempt(Uuid::from_u128(103)),
            },
        )
        .expect("submit close")
        .await
        .expect("close ack")
        .expect("close accepted");
    record_terminal_rx
        .await
        .expect("CloseFinished RecordTerminal held at barrier");

    let events = timeline
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let cancel_idx = events
        .iter()
        .position(|e| e == "harness_submit_reply")
        .expect("SessionClosed local cancel reply fired");
    let retire_idx = events
        .iter()
        .position(|e| e == "harness_retire")
        .expect("harness_retire fired");
    let membership_idx = events
        .iter()
        .position(|e| e == "callback_membership_retire")
        .expect("callback_membership_retire fired");
    let terminal_idx = events
        .iter()
        .position(|e| e == "close_record_terminal_started")
        .expect("close_record_terminal_started fired");
    assert!(
        cancel_idx < membership_idx && retire_idx < membership_idx && membership_idx < terminal_idx,
        "RunClosed must fire BEFORE CallbackMembership(Retire) and CloseFinished RecordTerminal: {events:?}"
    );
    assert!(rig.harness.binding_for(&session_id).is_none());
    assert_eq!(rig.harness.started_replies(), vec!["local_refusal"]);
    assert_eq!(
        rig.link
            .stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len(),
        1
    );

    // Deliver Central ending while CloseFinished RecordTerminal is STILL pending -> StopOwed & no ACP reply!
    let person_id = "01900000-0000-7000-8000-00000000bb09"
        .parse()
        .expect("person");
    let ending = DeliverEndingRequest::from_raise(
        &raised,
        Ending::Decided {
            answer: ProviderAnswer::Approval {
                option_id: OfferedOptionId::new(1).expect("opt"),
            },
            by: DecidedBy::Person { person_id },
        },
    )
    .expect("ending");
    let reply =
        rig.custody
            .handle_deliver_ending_with_ack(rig.authority, rig.link_attempt, ending, |_| {});
    assert_eq!(reply, Some(DeliverEndingReply::StopOwed {}));
    assert_eq!(rig.harness.started_replies(), vec!["local_refusal"]);

    release_record_terminal.notify_one();
    close_finished_rx.await.expect("CloseFinished delivered");
    let retire_count = timeline
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|e| e.as_str() == "harness_retire")
        .count();
    assert_eq!(retire_count, 1);

    stop.cancel();
    let _ = worker.await;
}

#[tokio::test]
async fn loading_run_gets_keyed_binding_and_close_while_loading_retires_cleanly() {
    let store_fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = store_fixture.record_session("rev01b-loading-close").await;
    let idle_target = store_fixture.record_session("rev01b-not-loaded").await;
    let session_id = String::from(target.session_id.clone());
    let idle_session_id = String::from(idle_target.session_id.clone());
    let timeline = Arc::new(Mutex::new(Vec::<String>::new()));

    let rig = build_custody_and_bindings(store_fixture.clock.clone(), Arc::clone(&timeline))
        .expect("custody setup");
    let registry = SessionOwnerRegistry::new(
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            store_fixture.store,
        )),
        store_fixture.clock,
        NonZeroUsize::new(8).expect("cap"),
        NonZeroUsize::new(8).expect("cap"),
    );
    registry.install_approval_binding_hook(Arc::new(
        crate::session_authority_adapters::ApprovalHooks(rig.bindings),
    ));

    let _idle_reg = registry.get_or_insert(idle_target, ConnectionEpoch(Uuid::from_u128(200)));
    assert!(rig.harness.binding_for(&idle_session_id).is_none());

    let (launch, _lane) = registry
        .get_or_insert(target, ConnectionEpoch(Uuid::from_u128(201)))
        .launch
        .expect("fresh launch");
    assert!(rig.harness.binding_for(&session_id).is_none());
    let address = launch.owner.address;
    let handle = launch.owner.handle.clone();

    let (restore_wire_tx, restore_wire_rx) = oneshot::channel::<RunAttempt<LoadAttempt>>();
    let (record_terminal_tx, record_terminal_rx) = oneshot::channel::<()>();
    let release_record_terminal = Arc::new(Notify::new());
    let stop = CancellationToken::new();
    let worker = tokio::spawn(launch.task.run(
        BarrierClosePorts {
            timeline: Arc::clone(&timeline),
            hold_restore_wire: true,
            restore_wire_seen: Some(restore_wire_tx),
            close_record_terminal_seen: Some(record_terminal_tx),
            release_close_record_terminal: Arc::clone(&release_record_terminal),
            close_finished_tx: None,
        },
        stop.clone(),
    ));

    handle
        .try_submit(
            address,
            SessionOwnerCommand::Restore {
                attempt: LoadAttempt(Uuid::from_u128(202)),
                via: RestoreVia::Load,
            },
        )
        .expect("submit restore")
        .await
        .expect("restore ack")
        .expect("restore accepted");
    let loading_run = restore_wire_rx
        .await
        .expect("owner emitted Restore wire while Loading");
    assert_eq!(
        handle
            .snapshots()
            .borrow()
            .lifecycle
            .approval_run_generation(),
        Some(loading_run.generation)
    );
    assert!(rig.harness.binding_for(&session_id).is_some());

    handle
        .try_submit(
            address,
            SessionOwnerCommand::Close {
                generation: loading_run.generation,
                attempt: CloseAttempt(Uuid::from_u128(203)),
            },
        )
        .expect("submit close while Loading")
        .await
        .expect("close ack")
        .expect("close accepted");
    record_terminal_rx
        .await
        .expect("committed close reached CloseFinished RecordTerminal");

    assert!(rig.harness.binding_for(&session_id).is_none());
    assert!(rig.harness.binding_for(&idle_session_id).is_none());

    release_record_terminal.notify_one();
    stop.cancel();
    let _ = worker.await;
}
