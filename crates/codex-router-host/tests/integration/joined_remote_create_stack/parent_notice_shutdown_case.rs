//! `approvals/DEL-15` V14 (R51): Mac A's notice lane shuts down ahead of its live link, observed
//! on the wire through the frame tap.
//!
//! - A delivery holds the lane's gate when Mac A's message system starts closing: the Host's
//!   own answer for it (`received`, `notHere`, or a failed forward as `centralFault`) still
//!   reaches the live wire, on the one connection, before the socket closes.
//! - Shutdown claims the lane before a later notice arrives: that notice is refused
//!   `unknownCall` on the live wire and the Host is never asked for it.
//! - With the socket already gone, shutdown completes all the same and nothing waits on it.

use central_link_protocol::{CorrelationId, LinkCallRefusal, MacCallKind, TypedCallResult};
use switchboard_message_system::{CloseReport, MessageSystemObservation, MessageSystemStatus};
use tokio::sync::watch;
use workspace_ids::CentralSessionId;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{ChildHolder, parent_proof};
use super::parent_notice_wire_cases::assert_settled_as_the_host_answered;

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1c1";
/// Runtime turns given to the close's first steps before a case acts on its progress.
const IDLE_TURNS: u32 = 1_024;

/// A live parent on Mac A with a delegate, and one of its notices held inside the Host port.
async fn hold_one_notice(
    stack: &TwoMacRemoteCreateStack,
) -> (ChildHolder, CentralSessionId, CorrelationId) {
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
    stack.mac_a.notice_hold.close();
    holder.raise(&child, 1).await;
    stack.mac_a.notice_hold.until_arrived(1).await;
    let held = stack
        .mac_a
        .wire
        .log()
        .mac_calls(MacCallKind::ApprovalNotice)
        .remove(0);
    (holder, child, held)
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
    // Arrange: one notice is held inside the Host port, holding the lane's gate.
    let stack = TwoMacRemoteCreateStack::start().await;
    let (mut holder, child, held) = hold_one_notice(&stack).await;
    let hold = &stack.mac_a.notice_hold;
    let wire = &stack.mac_a.wire;
    let mut status = stack.mac_a.mac.system.status();

    // Act: Mac A's message system starts closing while the delivery holds the gate.
    let closing = tokio::spawn(stack.mac_a.mac.system.close());
    until_stopping(&mut status).await;

    // Act / Assert (shutdown first): a later notice arrives on the still-live link.
    let late_request = holder.raise(&child, 2).await;
    let late = tokio::select! {
        biased;
        () = hold.until_arrived(2) => panic!("the Host was asked for a notice after shutdown"),
        _ = wire.until(|log| log.closed_connections() > 0) => {
            panic!("the link closed while the notice lane was still settling")
        }
        log = wire.until(|log| {
            log.mac_calls(MacCallKind::ApprovalNotice)
                .get(1)
                .is_some_and(|late| log.mac_reply(late).is_some())
        }) => log.mac_calls(MacCallKind::ApprovalNotice).remove(1),
    };
    let log = wire.log();
    assert_eq!(
        log.notice_request(&late).unwrap().as_str(),
        late_request.as_str()
    );
    assert_eq!(
        log.mac_replies(&late),
        [TypedCallResult::Refused {
            reason: LinkCallRefusal::UnknownCall
        }]
    );
    assert_eq!(
        log.mac_reply(&held),
        None,
        "the held delivery settled early"
    );

    // Act: the Host answers the held delivery; the close completes.
    hold.release();
    let report = closing.await.unwrap();

    // Assert (delivery first): the Host's own answer reached the wire before the socket
    // closed, on the one connection; the Host was only ever asked for the held notice.
    assert_eq!(report, CloseReport::Closed);
    let log = wire.log();
    assert_settled_as_the_host_answered(&hold.host_answers(), &log, std::slice::from_ref(&held));
    assert_eq!(log.connections(), 1);
    assert_eq!(log.registrations(), 1);
    let asked: Vec<String> = hold
        .host_asked()
        .iter()
        .map(|request| request.as_str().to_owned())
        .collect();
    assert_eq!(asked.len(), 1);
    assert_ne!(asked[0], late_request.as_str());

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
    let (holder, _, held) = hold_one_notice(&stack).await;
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
