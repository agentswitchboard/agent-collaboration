//! `approvals/DEL-15` V14 (R51): Mac A's notice lane shuts down ahead of its live link, observed
//! on the wire through the frame tap.
//!
//! - A delivery holds the lane's gate when Mac A's message system starts closing. The parent's
//!   exact run, busy on its first notice's turn, then keeps the id, and the Host's `Kept`
//!   reaches the live wire as `centralFault`, once, on the one connection, before the
//!   socket closes.
//! - Shutdown claims the lane before later notices arrive: each of them, raised back to back
//!   without waiting on a reply, is refused exactly `unknownCall` on the live wire under its
//!   own correlation, and the Host is never asked for any.
//! - A session the owner asks for in that time is refused `unknownCall` as well: a stopping Mac
//!   takes no new call of any kind.
//! - With the socket already gone, shutdown completes all the same and nothing waits on it.
//!
//! A notice still waiting in the lane's intake when its stop fires is refused `unknownCall`
//! by `MacCallHandle::close_permanently`; the link crate's lane tests force that queue.
#![expect(
    clippy::panic,
    reason = "Joined E2E case helpers fail immediately on a broken fixture precondition."
)]

use central_link_protocol::{
    CorrelationId, LinkCallRefusal, MacCallKind, MacCallReply, TypedCallResult,
    session_create_rpc::CreateRemoteSessionReply,
};
use switchboard_message_system::{
    CloseReport, MessageSystemObservation, MessageSystemStatus,
    approval_notice_driver::ApprovalNoticeDelivery,
};
use tokio::sync::watch;
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{ChildHolder, parent_proof};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1c1";
const LATE_CREATE: &str = "019a0000-0000-7000-8000-00000000d1c2";
/// Runtime turns given to the close's first steps before a case acts on its progress.
const IDLE_TURNS: u32 = 1_024;
/// Notices raised back to back after shutdown claimed the lane.
const LATE_NOTICES: u16 = 3;

/// A live parent on Mac A and its delegate child.
async fn live_parent(stack: &TwoMacRemoteCreateStack) -> (ChildHolder, CentralSessionId) {
    let (parent, _, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(stack, &parent).await;
    let mut holder = ChildHolder::open(stack).await;
    let child = holder.delegate_of(stack, &proof.central_session_id).await;
    (holder, child)
}

/// The child's notice `ordinal`, held inside the Host port: its wire correlation and request.
async fn hold_a_notice(
    stack: &TwoMacRemoteCreateStack,
    holder: &mut ChildHolder,
    child: &CentralSessionId,
    ordinal: u16,
) -> (CorrelationId, ApprovalRequestId) {
    let hold = &stack.mac_a.notice_hold;
    let arrived = hold.arrived();
    hold.close();
    let request = holder.raise(child, ordinal).await;
    hold.until_arrived(arrived + 1).await;
    let log = stack.mac_a.wire.log();
    let held = log
        .mac_calls(MacCallKind::ApprovalNotice)
        .into_iter()
        .find(|call| {
            log.notice_request(call)
                .is_some_and(|offered| offered.as_str() == request.as_str())
        })
        .unwrap_or_else(|| panic!("{request} was not offered on the wire"));
    (held, request)
}

/// The busy parent kept the notice, so Central still owes it.
fn is_kept_refusal(reply: &[TypedCallResult<MacCallReply>]) -> bool {
    matches!(
        reply,
        [TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault
        }]
    )
}

/// Resolves once the message system reports it is stopping, and the close has had turns.
async fn until_stopping(status: &mut watch::Receiver<MessageSystemObservation>) {
    let _ = status
        .wait_for(|observed| observed.status == MessageSystemStatus::Stopping)
        .await;
    for _ in 0..IDLE_TURNS {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_held_delivery_settles_on_the_wire_and_a_later_notice_is_refused_before_the_link_closes()
{
    // Arrange: the parent's run is busy on its first notice's turn; its second notice is held
    // inside the Host port, holding the lane's gate.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (mut holder, child) = live_parent(&stack).await;
    let busy_request = holder.raise(&child, 1).await;
    let busy_turn = tap.next().await;
    assert!(
        busy_turn.text.contains(busy_request.as_str()),
        "{}",
        busy_turn.text
    );
    let (held, held_request) = hold_a_notice(&stack, &mut holder, &child, 2).await;
    let hold = &stack.mac_a.notice_hold;
    let wire = &stack.mac_a.wire;
    let mut status = stack.mac_a.mac.system.status();

    // Act: Mac A's message system starts closing while the delivery holds the gate.
    let closing = tokio::spawn(stack.mac_a.mac.system.close());
    until_stopping(&mut status).await;

    // Act / Assert (shutdown first): later notices arrive on the still-live link.
    let mut late_requests = Vec::new();
    for ordinal in 3..3 + LATE_NOTICES {
        late_requests.push(holder.raise(&child, ordinal).await);
    }
    // The wire's notices so far: the busy one, the held one, then the late ones.
    let offered_before_late = 2;
    let late: Vec<CorrelationId> = tokio::select! {
        biased;
        () = hold.until_arrived(3) => panic!("the Host was asked for a notice after shutdown"),
        _ = wire.until(|log| log.closed_connections() > 0) => {
            panic!("the link closed while the notice lane was still settling")
        }
        log = wire.until(|log| {
            let calls = log.mac_calls(MacCallKind::ApprovalNotice);
            calls.len() >= offered_before_late + usize::from(LATE_NOTICES)
                && calls
                    .iter()
                    .skip(offered_before_late)
                    .all(|late| log.mac_reply(late).is_some())
        }) => log.mac_calls(MacCallKind::ApprovalNotice).split_off(offered_before_late),
    };
    let log = wire.log();
    let late_on_wire: Vec<String> = late
        .iter()
        .map(|call| log.notice_request(call).unwrap().as_str().to_owned())
        .collect();
    let raised: Vec<String> = late_requests
        .iter()
        .map(|request| request.as_str().to_owned())
        .collect();
    assert_eq!(late_on_wire, raised);
    for call in &late {
        assert_eq!(
            log.mac_replies(call),
            [TypedCallResult::Refused {
                reason: LinkCallRefusal::UnknownCall
            }],
            "{call:?}"
        );
    }
    assert_eq!(
        log.mac_reply(&held),
        None,
        "the held delivery settled early"
    );

    // Act / Assert: a session the owner asks for now is refused on the live wire too, and
    // none begins on the stopping Mac.
    let begun = stack.mac_a.kinds.create_hold.arrived();
    let created = stack
        .signin
        .client()
        .create_remote_session(TwoMacRemoteCreateStack::owner_request(
            LATE_CREATE,
            stack.mac_a.machine_id.clone(),
            Some(stack.workspace_a.clone()),
            stack.mac_a.root.path(),
            "acceptEdits",
            false,
        ))
        .await;
    assert!(
        !matches!(created, Ok(CreateRemoteSessionReply::Created { .. })),
        "{created:?}"
    );
    let log = wire.log();
    let creates = log.mac_calls(MacCallKind::CreateSession);
    assert_eq!(creates.len(), 1);
    assert_eq!(
        log.mac_replies(&creates[0]),
        [TypedCallResult::Refused {
            reason: LinkCallRefusal::UnknownCall
        }]
    );
    assert_eq!(stack.mac_a.kinds.create_hold.arrived(), begun);

    // Act: the held delivery reaches the Host, whose exact busy run keeps the id; the close
    // completes.
    hold.release();
    let report = closing.await.unwrap();

    // Assert (delivery first): the exact run kept it, and its refusal reached the wire
    // before the socket closed, once, on the one connection; the Host was asked for nothing
    // after shutdown.
    assert_eq!(report, CloseReport::Closed);
    let answered: Vec<(String, ApprovalNoticeDelivery)> = hold
        .host_answers()
        .into_iter()
        .map(|(request, delivery)| (request.as_str().to_owned(), delivery))
        .collect();
    assert_eq!(
        answered,
        [
            (
                busy_request.as_str().to_owned(),
                ApprovalNoticeDelivery::Received
            ),
            (
                held_request.as_str().to_owned(),
                ApprovalNoticeDelivery::Kept
            ),
        ]
    );
    let log = wire.until(|log| log.closed_connections() > 0).await;
    assert!(
        is_kept_refusal(&log.mac_replies(&held)),
        "held replies: {:?}, {}",
        log.mac_replies(&held),
        log.close_report()
    );
    assert_eq!(log.connections(), 1);
    assert_eq!(log.registrations(), 1);
    assert_eq!(hold.host_asked().len(), 2);

    busy_turn.release().await;
    drop(holder);
    stack.mac_a.supervisor.shutdown().await.unwrap();
    stack.mac_b.supervisor.shutdown().await.unwrap();
    assert_eq!(stack.mac_b.mac.system.close().await, CloseReport::Closed);
    stack.signin.close().await;
    stack.central.close().await.unwrap();
}

#[tokio::test]
async fn with_the_socket_already_gone_a_held_delivery_still_lets_shutdown_complete() {
    // Arrange: one notice is held inside the Host port; then Central's link goes away.
    let mut stack = TwoMacRemoteCreateStack::start().await;
    let (mut holder, child) = live_parent(&stack).await;
    let (held, _) = hold_a_notice(&stack, &mut holder, &child, 1).await;
    let mut status = stack.mac_a.mac.system.status();
    stack.central.interrupt_link().await.unwrap();
    let _ = status
        .wait_for(|observed| observed.status != MessageSystemStatus::Connected)
        .await;

    // Act: the message system closes while the delivery holds the gate, then the Host
    // answers.
    let closing = tokio::spawn(stack.mac_a.mac.system.close());
    until_stopping(&mut status).await;
    stack.mac_a.notice_hold.release();
    let report = closing.await.unwrap();

    // Assert: shutdown completed; with no socket, nothing was written for the held notice.
    assert_eq!(report, CloseReport::Closed);
    assert_eq!(stack.mac_a.wire.log().mac_replies(&held), []);
    assert_eq!(stack.mac_a.notice_hold.host_answers().len(), 1);

    drop(holder);
    stack.mac_a.supervisor.shutdown().await.unwrap();
    stack.mac_b.supervisor.shutdown().await.unwrap();
    assert_eq!(stack.mac_b.mac.system.close().await, CloseReport::Closed);
    stack.signin.close().await;
    stack.central.close().await.unwrap();
}
