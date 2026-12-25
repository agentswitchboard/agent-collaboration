//! A waiting agent's unanswered Raise on a link that stays registered and carries mail.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "A broken journey step must fail its test."
)]

use std::{sync::Arc, time::Duration};

use approval_request_protocol::{OfferView, Raise};
use central_link_protocol::{
    ReceiptResult, SessionRequestProof, session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    machine_link_boundary::{assert_welcome, queue_direct_mail},
    session_link_scenarios::{register, register_session},
};
use collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE;
use fleet_identity_protocol::RegisterFleetSessionReply;
use fleet_runtime::PausePoint;
use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use switchboard_machine_core_store::{InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore};
use switchboard_message_custody::{
    custody_task::CustodyTaskEvent,
    flush_clock::{FlushJitter, MachineFlushJitter},
    flush_marks::next_mark_after,
    receipt_delivery::ReceiptFrameOutcome,
};
use switchboard_message_system::{CentralWorkOutcome, test_support::DriverWait};
use workspace_ids::SessionRef;

use super::{AGENT_SESSION, JoinedApprovalStack, announce_tool_call, ask_permission};

#[derive(Clone, Copy, Debug)]
enum FirstRaise {
    RolledBack,
    ReplyPastDeadline,
}

#[tokio::test]
async fn a_rolled_back_raise_reaches_central_again_on_the_live_link() {
    unanswered_raise(FirstRaise::RolledBack).await;
}

#[tokio::test]
async fn a_raise_whose_reply_was_late_replays_on_the_live_link_without_a_second_row() {
    unanswered_raise(FirstRaise::ReplyPastDeadline).await;
}

async fn unanswered_raise(first: FirstRaise) {
    let mut stack = JoinedApprovalStack::start().await;
    let session = stack.register_session_with_central(AGENT_SESSION).await;
    let _lease = stack
        .client
        .owner_approval_bindings()
        .install(AGENT_SESSION.to_owned(), stack.run, stack.turn, 1)
        .expect("turn lease");
    announce_tool_call(&mut stack).await;
    let calls = stack.mac.system.central_calls();
    let link = calls.registered_link().unwrap();
    // The Mac fixture's known inbox belongs to a separate local session.
    let registered = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            stack.central.organization_id.clone(),
            register(stack.enrolled.address.session_id.as_str()).unwrap(),
            stack.clock.monotonic_now().after(Duration::from_secs(10)),
        )
        .await;
    assert!(matches!(registered, CentralWorkOutcome::Answered(
        RegisterFleetSessionReply::Registered { address, .. }
    ) if address == stack.enrolled.address));

    let (sent, mut attempts) = tokio::sync::mpsc::unbounded_channel();
    stack
        .core
        .link_bridge
        .observe_raises_at_bridge(Arc::new(move |request: &Raise| {
            sent.send(request.clone()).unwrap();
        }));
    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let pauses = runtime.runtime().pause_points();
    let store = runtime.runtime().statement_host();
    let mut arrived = pauses.hold_central(PausePoint::BeforeApprovalCarrierTurn);
    ask_permission(&mut stack, 4801).await;
    arrived.until_held().await;
    let original = attempts
        .try_recv()
        .expect("the agent's Raise crossed the bridge");
    assert_eq!(original.requesting_session(), &session);
    let mut dispatched = pauses.hold_central(PausePoint::AfterCentralCallDispatch);
    if matches!(first, FirstRaise::RolledBack) {
        // Arm rejection only after this Raise's INSERT has run in the
        // transaction now paused immediately before commit.
        store.approval_write_probe().arm(None);
        let mut committing = store.hold_before_approval_commit();
        arrived.release();
        committing.until_held().await;
        let writes = store
            .approval_write_probe()
            .trace()
            .expect("the Raise took the write probe");
        assert!(
            writes
                .iter()
                .any(|(_, sql)| sql.starts_with("INSERT INTO approval_lifecycle_requests")),
            "the held transaction did not insert the approval: {writes:?}"
        );
        store.fail_next_approval_after_write();
        committing.release();
    } else {
        arrived.release();
    }
    dispatched.until_held().await;
    assert_eq!(
        calls.registered_link().unwrap(),
        link,
        "link changed during dispatch"
    );
    let requests = Statement {
        sql: "SELECT request_id, router_run_id, holder_session_id, contents_digest, offer_json, record_state, first_saved_at, deadline_ms FROM approval_lifecycle_requests",
        args: vec![],
    };
    let initial = store.read(requests.clone()).await.unwrap().rows;
    match first {
        FirstRaise::RolledBack => assert!(initial.is_empty(), "the failed Raise committed"),
        FirstRaise::ReplyPastDeadline => {
            assert_single_request(&initial, &original);
            // Central has committed but cannot write the reply until released.
            stack.clock.advance(Duration::from_secs(31)).unwrap();
        }
    }
    // Observe both ends of a repeat. The bridge sees the body before submission,
    // while the carrier pause proves that a second call actually reached Central.
    let mut replay = pauses.hold_central(PausePoint::BeforeApprovalCarrierTurn);
    dispatched.release();
    let reached_again = {
        let progress = async {
            drop(
                stack
                    .mac
                    .driver_waits
                    .wait_for(|wait| *wait == DriverWait::Idle)
                    .await
                    .unwrap(),
            );
            assert_eq!(
                calls.registered_link().unwrap(),
                link,
                "link changed after the first attempt"
            );
            // Wait until custody has armed the five-second retry before moving time.
            let retry_due = stack.clock.monotonic_now().after(Duration::from_secs(5));
            stack.clock.not_due_check_now(retry_due).await;
            // The proposed first retry is five seconds after settlement.
            // The independent mail receipt, not elapsed time, ends observation.
            stack.clock.advance(Duration::from_secs(5)).unwrap();
            deliver_mail_to_mac(&mut stack).await;
        };
        tokio::pin!(progress);
        tokio::select! {
            biased;
            () = replay.until_held() => {
                replay.release();
                progress.await;
                true
            }
            () = &mut progress => {
                replay.release();
                false
            }
        }
    };
    assert_eq!(
        calls.registered_link().unwrap(),
        link,
        "the Mac reconnected"
    );
    let stored = store.read(requests).await.unwrap().rows;
    let mut repeats = Vec::new();
    while let Ok(request) = attempts.try_recv() {
        repeats.push(request);
    }
    stack.close().await;

    // A committed first attempt can leave exactly one row even if the Mac
    // never learns the outcome. Require a repeat as well as the durable row.
    assert!(
        reached_again && !repeats.is_empty(),
        "{first:?}: missing replay of {} after confirmed mail on the same link, bridge repeats={}, reached Central={reached_again}, Central rows={}",
        original.request_id(),
        repeats.len(),
        stored.len()
    );
    assert!(
        repeats.iter().all(|request| request == &original),
        "a repeated Raise changed the request id or body for {}",
        original.request_id()
    );
    assert_single_request(&stored, &original);
    if matches!(first, FirstRaise::ReplyPastDeadline) {
        assert!(
            stored == initial,
            "replay changed the saved request or its window"
        );
    }
}

fn assert_single_request(rows: &[Vec<SqlValue>], original: &Raise) {
    let [row] = rows else {
        panic!(
            "expected one approval row for {}, found {}",
            original.request_id(),
            rows.len()
        );
    };
    let [
        SqlValue::Text(id),
        SqlValue::Text(run),
        SqlValue::Text(session),
        SqlValue::Text(digest),
        SqlValue::Text(offer),
        SqlValue::Text(state),
        SqlValue::Text(_),
        SqlValue::Integer(_),
    ] = row.as_slice()
    else {
        panic!(
            "missing provider approval fields for {}",
            original.request_id()
        );
    };
    assert_eq!(id, original.request_id().as_str());
    assert_eq!(run, original.router_run().as_str());
    assert_eq!(session, original.requesting_session().as_str());
    assert_eq!(digest, original.contents_digest().unwrap().as_str());
    assert!(
        serde_json::from_str::<OfferView>(offer).unwrap() == original.offer_view(),
        "stored offer changed for {id}"
    );
    assert_eq!(state, "waiting");
}

async fn deliver_mail_to_mac(stack: &mut JoinedApprovalStack) {
    let mut sender = stack.central.connect().await.unwrap();
    assert_welcome(&mut sender).await.unwrap();
    let source = SessionRef {
        machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
        session_id: "approval-mail-sender".parse().unwrap(),
    };
    let (central_session_id, secret) = register_session(
        &mut sender,
        &stack.central.organization_id,
        source.session_id.as_str(),
    )
    .await
    .unwrap();
    let message = queue_direct_mail(
        &mut sender,
        &source,
        &SessionRequestProof {
            central_session_id,
            secret,
        },
        &stack.enrolled.address,
        0x4801,
        stack.clock.utc_now(),
    )
    .await
    .unwrap();
    let mut inbox = InboxStore::new(
        MachineLocalStore::open(&stack.enrolled.root().join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap(),
    );
    loop {
        let pending = inbox.pending_receipts().await.unwrap();
        assert!(pending.corrupt_rows.is_empty(), "{pending:?}");
        if pending.healthy.iter().any(|row| row.message_id == message) {
            break;
        }
        tokio::task::yield_now().await;
    }
    // Receipts flush on the next 1-minute mark with the Mac's deterministic jitter.
    let now_ms = stack.clock.utc_now().timestamp_millis();
    let mark = next_mark_after(SyncTime::from_unix_millis(now_ms));
    let jitter = MachineFlushJitter::new(&stack.enrolled.address.machine_id).jitter_millis(mark);
    let wake = SyncTime::from_unix_millis(mark.unix_millis() + jitter);
    let wait_ms = u64::try_from(wake.unix_millis().saturating_sub(now_ms)).unwrap();
    stack
        .clock
        .not_due_check_now(
            stack
                .clock
                .monotonic_now()
                .after(Duration::from_millis(wait_ms)),
        )
        .await;
    stack.clock.advance_to(wake).unwrap();
    loop {
        match stack.mac.events.recv().await.expect("live custody") {
            CustodyTaskEvent::Receipt(ReceiptFrameOutcome::Confirmed { results }) => {
                assert_eq!(results, [ReceiptResult::Recorded]);
                break;
            }
            CustodyTaskEvent::Flush(_) => {}
            other @ (CustodyTaskEvent::Receipt(_)
            | CustodyTaskEvent::Operator(_)
            | CustodyTaskEvent::Failed(_)) => {
                panic!("unexpected custody event for {message}: {other:?}")
            }
        }
    }
    let runtime = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let delivery = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT state FROM mail_messages WHERE message_id=?",
            args: vec![SqlValue::Text(message.to_string())],
        })
        .await
        .unwrap();
    assert_eq!(delivery.rows, [vec![SqlValue::Text("delivered".into())]]);
    sender
        .close(reqwest_websocket::CloseCode::Normal, None)
        .await
        .unwrap();
}
