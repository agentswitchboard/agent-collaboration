//! Translate the socket's renewal snapshot into one bounded approval read.
use central_link_protocol::{MacCallDeliveryKey, MacCallKind, SocketMacCallState};
use central_storage::StoreFailure;
use fleet_approvals::{
    ApprovalEnrollment,
    approval_renewal_debt::{RenewalItem, RenewalScan, read_renewal_debt},
};
use fleet_contracts::MachineConnectionAttachment;
use fleet_runtime_ports::{CentralStore, SyncTime};
use workspace_ids::RouterRunId;

pub struct ApprovalRenewal(RenewalScan);

impl ApprovalRenewal {
    pub fn for_socket(socket: &SocketMacCallState, run: Option<RouterRunId>) -> Self {
        let excluded = socket
            .excluded_from_renewal()
            .filter_map(|item| match item {
                MacCallDeliveryKey::Ending(id, run) => {
                    Some(RenewalItem::Ending(id.clone(), run.clone()))
                }
                MacCallDeliveryKey::Notice(id, session) => {
                    Some(RenewalItem::Notice(id.clone(), session.clone()))
                }
                MacCallDeliveryKey::ScheduleRunStart(..) => None,
            })
            .collect();
        Self(RenewalScan {
            run: run.filter(|_| socket.handles(MacCallKind::DeliverEnding)),
            notices: socket.handles(MacCallKind::ApprovalNotice),
            excluded,
        })
    }

    pub async fn read(
        self,
        store: &impl CentralStore,
        machine: &MachineConnectionAttachment,
        now: SyncTime,
    ) -> Result<bool, StoreFailure> {
        let enrollment = ApprovalEnrollment {
            machine_id: machine.machine_id().clone(),
            enrollment_id: machine.enrollment_id().clone(),
        };
        read_renewal_debt(store, machine.organization_id(), &enrollment, self.0, now).await
    }
}
