#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The isolated `ApprovalNotice` lane (`approvals/DEL-15`, M4; rules R51 to R53).
//!
//! Central pushes an id-only notice to the Mac holding a destination session. Each notice is
//! fenced against the live link first: its organization, enrollment and physical connection
//! must be the ones this lane serves, or it is refused `WrongTarget` and the Host is never
//! asked. A fenced notice goes to the Host's [`ApprovalNoticeDeliveryPort`], which answers
//! `Received` only once the session's exact run accepted the id-only prompt on its live link, and `NotHere` for a session this Mac does not hold live.
//!
//! The fence is taken again under the gate, right before the Host is asked, so a registration
//! withdrawn or replaced while the delivery waited to run is refused `WrongTarget` too.
//!
//! One gate orders Host delivery against the lane's shutdown. A delivery holds the gate from
//! before it asks the Host until its answer is settled; shutdown takes the gate exclusively.
//! When shutdown takes it first, every later notice is refused `UnknownCall` and the Host is
//! never asked. When a delivery holds it first, shutdown waits for that answer, so a
//! `Received` the Host already accepted reaches the live link. Notices still queued at
//! shutdown, and any that arrive after it, are refused `UnknownCall` too; none is dropped, so
//! the link stays open. The message unit stops this lane before the link itself, and the link
//! writes every answer already given before it closes the socket.

use std::sync::Arc;

pub use central_link_protocol::wake_rpc::CentralSessionId;
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply,
    approval_rpc::{ApprovalNoticeReply, ApprovalNoticeTarget},
};
use futures_util::future::BoxFuture;
use switchboard_central_link::{
    central_call_lane::CentralCallHandle,
    lease_source::WorkLinkEnrollment,
    link_lane::{IncomingMacCall, MacCallHandle},
};
pub use switchboard_coordination_ports::approval_tools::ApprovalRequestId;
use tokio::sync::{RwLock, watch};

/// What the Host did with one notice for one session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalNoticeDelivery {
    /// The session took the prompt.
    Received,
    /// The busy queue has not yet submitted this prompt.
    Kept,
    /// Submission might have reached the session.
    NotKnown,
    /// No live run of that session is on this Mac: unknown, cold, closed or ended.
    NotHere,
    /// The live run could not take the notice; Central keeps it pullable.
    Failed,
}

/// The Host side of the notice lane: deliver one id to one session's live run.
pub trait ApprovalNoticeDeliveryPort: Send + Sync {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery>;
}

/// The lane's shutdown/acceptance gate: `true` once shutdown has claimed it.
#[derive(Clone, Default)]
pub(crate) struct NoticeGate(Arc<RwLock<bool>>);

impl NoticeGate {
    /// Claims the gate for shutdown, after every delivery already holding it has settled.
    pub(crate) async fn shut(&self) {
        *self.0.write().await = true;
    }
}

/// Serves one generation's notice lane until shutdown or until the lane closes.
pub(crate) async fn run_approval_notice_calls(
    mac_calls: MacCallHandle,
    central_calls: CentralCallHandle,
    port: Arc<dyn ApprovalNoticeDeliveryPort>,
    gate: NoticeGate,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut deliveries = tokio::task::JoinSet::new();
    loop {
        while deliveries.try_join_next().is_some() {}
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopped| *stopped) => break,
            Some(_) = deliveries.join_next(), if !deliveries.is_empty() => {}
            incoming = mac_calls.next_call() => {
                let Some(call) = incoming else { break };
                if let Some(delivery) = fenced(call, &central_calls, &port, &gate) {
                    deliveries.spawn(delivery);
                }
            }
        }
    }
    // Queued notices are refused now, and every later one is refused by the demux on the
    // live link; neither reaches the Host.
    mac_calls.close_permanently();
    gate.shut().await;
    while deliveries.join_next().await.is_some() {}
}

/// The live-link fence, then the delivery to run; a refused notice is answered here.
fn fenced(
    call: IncomingMacCall,
    central_calls: &CentralCallHandle,
    port: &Arc<dyn ApprovalNoticeDeliveryPort>,
    gate: &NoticeGate,
) -> Option<BoxFuture<'static, ()>> {
    let IncomingMacCall {
        connection,
        request,
        answer,
    } = call;
    let MacCall::ApprovalNotice(envelope) = *request else {
        let _ = answer.refuse(LinkCallRefusal::UnknownCall);
        return None;
    };
    // The live-link fence against the link's registration as it stands when it is called.
    let fenced_target = envelope.target.clone();
    let arrived_on = connection.admitted().connection.clone();
    let central_calls = central_calls.clone();
    let still_live = move || {
        let live = central_calls.registered_work_link().ok();
        targets_live_link(
            &fenced_target,
            &arrived_on,
            live.as_ref()
                .map(|link| (link.connection(), link.enrollment())),
        )
    };
    if !still_live() {
        let _ = answer.refuse(LinkCallRefusal::WrongTarget);
        return None;
    }
    let target = envelope.target;
    let request_id = envelope.body.request_id;
    let port = Arc::clone(port);
    let gate = gate.clone();
    Some(Box::pin(async move {
        let session = target.session_id.clone();
        // The registration may be withdrawn or replaced before this delivery runs: the fence
        // is taken again under the gate, right before the Host is asked.
        deliver_through_gate(
            &gate,
            port.as_ref(),
            session,
            request_id,
            still_live,
            |settled| {
                let _ = match settled {
                    Ok(reply) => answer.answer(MacCallReply::approval_notice(target, reply)),
                    Err(refusal) => answer.refuse(refusal),
                };
            },
        )
        .await;
    }))
}

/// The live-link fence: the notice names this link's organization, enrollment and machine,
/// and arrived on the connection that holds the link's registration now.
pub(crate) fn targets_live_link<Connection: PartialEq>(
    target: &ApprovalNoticeTarget,
    arrived_on: &Connection,
    live: Option<(&Connection, &WorkLinkEnrollment)>,
) -> bool {
    live.is_some_and(|(connection, enrollment)| {
        connection == arrived_on
            && target.organization_id == enrollment.organization_id
            && target.enrollment_id == enrollment.enrollment_id
            && target.machine_id == enrollment.machine_id
    })
}

/// One fenced notice through the shutdown/acceptance gate. `settle` receives the wire answer
/// while the gate is still held, so shutdown cannot overtake an answer the Host already gave.
/// Under the gate, right before the Host is asked, `still_live` takes the live-link fence again:
/// a registration withdrawn or replaced since admission is refused `WrongTarget`, and the
/// Host is never asked.
pub(crate) async fn deliver_through_gate(
    gate: &NoticeGate,
    port: &dyn ApprovalNoticeDeliveryPort,
    session: CentralSessionId,
    request_id: ApprovalRequestId,
    still_live: impl FnOnce() -> bool,
    settle: impl FnOnce(Result<ApprovalNoticeReply, LinkCallRefusal>),
) {
    let shut = gate.0.read().await;
    if *shut {
        settle(Err(LinkCallRefusal::UnknownCall));
        return;
    }
    if !still_live() {
        settle(Err(LinkCallRefusal::WrongTarget));
        return;
    }
    let settled = match port.deliver_notice(session, request_id).await {
        ApprovalNoticeDelivery::Received => Ok(ApprovalNoticeReply::Received {}),
        ApprovalNoticeDelivery::NotHere => Ok(ApprovalNoticeReply::NotHere {}),
        ApprovalNoticeDelivery::Failed
        | ApprovalNoticeDelivery::Kept
        | ApprovalNoticeDelivery::NotKnown => Err(LinkCallRefusal::CentralFault),
    };
    settle(settled);
    drop(shut);
}

#[cfg(test)]
#[path = "approval_notice_driver_test.rs"]
mod tests;

/// Drive a real notice and then take the shutdown gate in Host route tests.
#[cfg(all(feature = "test-support", debug_assertions))]
pub async fn deliver_then_shut_for_test(
    port: &dyn ApprovalNoticeDeliveryPort,
    session: CentralSessionId,
    request: ApprovalRequestId,
) -> ApprovalNoticeDelivery {
    let gate = NoticeGate::default();
    let mut result = None;
    deliver_through_gate(
        &gate,
        port,
        session,
        request,
        || true,
        |answer| result = Some(answer),
    )
    .await;
    gate.shut().await;
    match result {
        Some(Ok(ApprovalNoticeReply::Received {})) => ApprovalNoticeDelivery::Received,
        Some(Ok(ApprovalNoticeReply::NotHere {})) => ApprovalNoticeDelivery::NotHere,
        Some(Err(_)) | None => ApprovalNoticeDelivery::Failed,
    }
}
