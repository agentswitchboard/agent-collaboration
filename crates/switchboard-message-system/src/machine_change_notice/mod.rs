//! Only the registered socket may invalidate local state. No handler waits on I/O.
use central_link_protocol::{
    LinkCallRefusal, MacCall, MacCallReply, MachineChangeNoticeReply, MachineChangeTopic,
};
use switchboard_central_link::central_call_lane::RegisteredWorkLink;
use switchboard_central_link::{central_call_lane::CentralCallHandle, link_lane::IncomingMacCall};
use tokio::sync::{broadcast, watch};
use workspace_ids::SessionApprovalId;
use workspace_ids::{CentralSessionId, WakeId, WorkspaceId};

/// An approval change wakes the local claimer, which checks standing with Central.
pub trait SessionAdmissionApprovedPort: Send + Sync {
    fn notify_approved(&self, approval_id: SessionApprovalId);
}

#[derive(Clone, Debug, Default)]
pub struct KeepWarmInvalidation {
    pub workspace_id: Option<WorkspaceId>,
    pub session_id: Option<CentralSessionId>,
}

pub struct KeepWarmPushWake(broadcast::Receiver<KeepWarmInvalidation>);

impl KeepWarmPushWake {
    pub async fn changed(&mut self) -> Option<KeepWarmInvalidation> {
        match self.0.recv().await {
            Ok(change) => Some(change),
            // A burst can invalidate more than one scope. Refresh all if any were lost.
            Err(broadcast::error::RecvError::Lagged(_)) => Some(KeepWarmInvalidation::default()),
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

pub(crate) struct WakePushWake(broadcast::Receiver<WakeId>);

impl WakePushWake {
    pub(crate) async fn changed(&mut self, id: &WakeId) {
        loop {
            match self.0.recv().await {
                Ok(changed) if &changed != id => continue,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => return,
                Err(broadcast::error::RecvError::Closed) => std::future::pending().await,
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct MachineChangeNoticePort {
    warm: broadcast::Sender<KeepWarmInvalidation>,
    wakes: broadcast::Sender<WakeId>,
    admissions: watch::Sender<()>,
    controls: watch::Sender<Option<RegisteredWorkLink>>,
}

impl Default for MachineChangeNoticePort {
    fn default() -> Self {
        Self {
            warm: broadcast::channel(64).0,
            wakes: broadcast::channel(256).0,
            admissions: watch::channel(()).0,
            controls: watch::channel(None).0,
        }
    }
}

impl MachineChangeNoticePort {
    pub(crate) fn session_admission_changes(&self) -> watch::Receiver<()> {
        self.admissions.subscribe()
    }
    pub(crate) fn controls(&self) -> watch::Receiver<Option<RegisteredWorkLink>> {
        self.controls.subscribe()
    }
    pub(crate) fn keep_warm(&self) -> KeepWarmPushWake {
        KeepWarmPushWake(self.warm.subscribe())
    }
    pub(crate) fn wake_changes(&self) -> WakePushWake {
        WakePushWake(self.wakes.subscribe())
    }
    pub(crate) fn wake_changed(&self, id: WakeId) {
        let _ = self.wakes.send(id);
    }

    pub(crate) fn receive(
        &self,
        call: IncomingMacCall,
        lane: &CentralCallHandle,
        admission: &dyn SessionAdmissionApprovedPort,
    ) {
        let MacCall::MachineChangeNotice(envelope) = *call.request else {
            let _ = call.answer.refuse(LinkCallRefusal::UnknownCall);
            return;
        };
        let target = envelope.target;
        let Some(link) = lane.registered_work_link().ok().filter(|link| {
            let enrollment = link.enrollment();
            link.connection() == &call.connection.admitted().connection
                && target.organization_id == enrollment.organization_id
                && target.machine_id == enrollment.machine_id
                && target.enrollment_id == enrollment.enrollment_id
        }) else {
            let _ = call.answer.refuse(LinkCallRefusal::WrongTarget);
            return;
        };
        match envelope.body.topic {
            MachineChangeTopic::KeepWarmPolicy {
                workspace_id,
                session_id,
            } => {
                let _ = self.warm.send(KeepWarmInvalidation {
                    workspace_id,
                    session_id,
                });
            }
            MachineChangeTopic::SessionApprovalChanged { approval_id } => {
                admission.notify_approved(approval_id);
                self.admissions.send_replace(());
            }
            MachineChangeTopic::WakeChanged { wake_id } => self.wake_changed(wake_id),
            MachineChangeTopic::SessionControlChanged { .. } => {
                self.controls.send_replace(Some(link));
            }
        }
        let _ = call.answer.answer(MacCallReply::machine_change_notice(
            target,
            MachineChangeNoticeReply::Received {},
        ));
    }
}
