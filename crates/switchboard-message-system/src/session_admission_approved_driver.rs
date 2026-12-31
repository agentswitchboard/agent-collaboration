//! Receive Central's best-effort wake for a locally queued interactive admission.

use std::sync::Arc;

use crate::SessionAdmissionApprovedPort;
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply, SessionAdmissionApprovedReply,
};
use switchboard_central_link::{
    central_call_lane::CentralCallHandle,
    link_lane::{IncomingMacCall, MacCallHandle},
};
use tokio::sync::watch;

pub(crate) async fn run_session_admission_approved_calls(
    mac_calls: MacCallHandle,
    central_calls: CentralCallHandle,
    port: Arc<dyn SessionAdmissionApprovedPort>,
    changes: crate::machine_change_notice_driver::MachineChangeNoticePort,
    mut shutdown: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stopped| *stopped) => break,
            incoming = mac_calls.next_call() => {
                let Some(call) = incoming else { break };
                if matches!(*call.request, MacCall::MachineChangeNotice(_)) {
                    changes.receive(call, &central_calls, port.as_ref());
                } else {
                    receive_approval(call, &central_calls, port.as_ref());
                }
            }
        }
    }
    mac_calls.close_permanently();
}

fn receive_approval(
    call: IncomingMacCall,
    central_calls: &CentralCallHandle,
    port: &dyn SessionAdmissionApprovedPort,
) {
    let MacCall::SessionAdmissionApproved(envelope) = *call.request else {
        let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
        return;
    };
    let target = envelope.target;
    let live = central_calls.registered_work_link().is_ok_and(|link| {
        let enrollment = link.enrollment();
        link.connection() == &call.connection.admitted().connection
            && target.organization_id == enrollment.organization_id
            && target.machine_id == enrollment.machine_id
            && target.enrollment_id == enrollment.enrollment_id
    });
    if !live {
        let _ = call.answer.refuse(LinkCallRefusal::WrongTarget);
        return;
    }
    port.notify_approved(envelope.body.approval_id);
    let _ = call.answer.answer(MacCallReply::session_admission_approved(
        target,
        SessionAdmissionApprovedReply::Received {},
    ));
}
