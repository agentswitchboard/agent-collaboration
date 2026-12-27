//! Release the physical delivery slot only after settlement commits.
use super::{
    ApprovalDelivery, ApprovalHolderTarget, ApprovalNoticeTarget, MacCallAddress,
    MacCallDeliveryKey, SettledApprovalMacCall,
};
impl<Transactions> ApprovalDelivery<Transactions> {
    pub(crate) async fn reclaim_settled(&self, settled: Vec<SettledApprovalMacCall>) {
        for item in settled {
            let (address, key) = match item {
                SettledApprovalMacCall::Ending { holder, request_id } => {
                    let run = holder.run.router_run;
                    (
                        MacCallAddress::DeliverEnding(ApprovalHolderTarget {
                            organization_id: holder.organization_id,
                            machine_id: holder.run.enrollment.machine_id,
                            enrollment_id: holder.run.enrollment.enrollment_id,
                            router_run: run.clone(),
                        }),
                        MacCallDeliveryKey::Ending(request_id, run),
                    )
                }
                SettledApprovalMacCall::Notice {
                    organization,
                    destination,
                    request_id,
                } => {
                    let session = destination.session_id;
                    (
                        MacCallAddress::ApprovalNotice(ApprovalNoticeTarget {
                            organization_id: organization,
                            machine_id: destination.enrollment.machine_id,
                            enrollment_id: destination.enrollment.enrollment_id,
                            session_id: session.clone(),
                        }),
                        MacCallDeliveryKey::Notice(request_id, session),
                    )
                }
            };
            self.transport.reclaim_mac_call(address, key).await;
        }
    }
}
