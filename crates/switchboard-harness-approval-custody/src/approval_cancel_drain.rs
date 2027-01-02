//! Reserve and settle outstanding response waits before handing cancellation to a wire.
use crate::{
    ConnectionApprovalScopeHandle, HarnessRequestPayloads, OwnerApprovalBindings,
    OwnerApprovalDrain,
};
use switchboard_harness_contracts::{
    CancelDrainReport, CancelDrainStart, CancelDrainWait, DispatchAuthorization, DispatchResult,
    ReplyAdmission, RunRetirement, WorkReply,
};
use switchboard_harness_shared_mechanics::cancel_wait::{CancelWaitBegin, CancelWaitTable};
use tokio_util::task::TaskTracker;
pub struct OwnerCancelDrainExecutor<P: HarnessRequestPayloads, S: ConnectionApprovalScopeHandle> {
    approvals: OwnerApprovalBindings<P, S>,
    waits: CancelWaitTable<OwnerApprovalDrain<P>>,
}

enum CancelDrainExit {
    Finished,
    Relinquished,
}

impl<P: HarnessRequestPayloads, S: ConnectionApprovalScopeHandle> OwnerCancelDrainExecutor<P, S> {
    pub fn new(approvals: OwnerApprovalBindings<P, S>) -> Self {
        Self {
            approvals,
            waits: CancelWaitTable::new(),
        }
    }

    pub fn begin_work(
        &mut self,
        session: &str,
        authorization: DispatchAuthorization,
        reserve_reply: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
        tasks: &TaskTracker,
        retired: RunRetirement,
    ) -> CancelDrainStart {
        let Some(drain) = self.approvals.begin_cancel(session, &authorization) else {
            return CancelDrainStart::AlreadyDrained;
        };
        let (completion, drain) =
            match self
                .waits
                .begin(authorization.clone(), drain, reserve_reply)
            {
                CancelWaitBegin::Refused(refusal) => return CancelDrainStart::Refused(refusal),
                CancelWaitBegin::Waiting { completion, drain } => (completion, drain),
            };
        tasks.spawn(async move {
            let exit = tokio::select! {
                biased;
                () = drain.settle_pending_approvals() => CancelDrainExit::Finished,
                () = retired => CancelDrainExit::Relinquished,
            };
            match exit {
                CancelDrainExit::Finished => completion.send(WorkReply::Dispatch(
                    DispatchResult::CancelDrainFinished(authorization),
                )),
                CancelDrainExit::Relinquished => drop(completion),
            }
        });
        CancelDrainStart::Waiting
    }

    pub fn take_report(
        &mut self,
        authorization: &DispatchAuthorization,
        wait: CancelDrainWait,
    ) -> CancelDrainReport {
        self.waits
            .take_report(authorization, wait, OwnerApprovalDrain::pending_responses)
    }
    pub fn discard(&mut self, authorization: &DispatchAuthorization) {
        let _removed = self.waits.discard(authorization);
    }
}
