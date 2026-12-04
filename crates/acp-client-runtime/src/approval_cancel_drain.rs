//! Per-owner executor for an exact turn's outstanding ACP responses.

use std::{collections::BTreeMap, sync::Arc};

use provider_session_machines::session_owner::{
    CancelDrainReport, DispatchAuthorization, DispatchResult,
};
use switchboard_harness_contracts::{
    CancelDrainStart, CancelReservationRefusal, ReplyAdmission, RunRetirement, WorkReply,
    WriterState,
};
use tokio_util::task::TaskTracker;

use crate::{
    AcpRequestPayloads, approval_drain::OwnerApprovalDrain,
    approval_turn_cancellation::OwnerApprovalBindings, owner_wire::OwnerAcpWire,
};
#[cfg(test)]
use tokio_util::sync::CancellationToken;

#[cfg(test)]
#[path = "approval_turn_cancellation_test.rs"]
mod tests;

pub(crate) struct OwnerCancelDrainExecutor<P: AcpRequestPayloads> {
    approvals: OwnerApprovalBindings<P>,
    pending: BTreeMap<DispatchAuthorization, Arc<OwnerApprovalDrain<P>>>,
}

enum CancelDrainExit {
    Finished,
    Relinquished,
}

impl<P: AcpRequestPayloads> OwnerCancelDrainExecutor<P> {
    pub fn new(approvals: OwnerApprovalBindings<P>) -> Self {
        Self {
            approvals,
            pending: BTreeMap::new(),
        }
    }

    pub(crate) fn begin_work(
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
        let completion = match reserve_reply() {
            ReplyAdmission::Reserved(completion) => completion,
            ReplyAdmission::Refused(WriterState::Full) => {
                return CancelDrainStart::Refused(CancelReservationRefusal::Full);
            }
            ReplyAdmission::Refused(WriterState::Stopped) => {
                return CancelDrainStart::Refused(CancelReservationRefusal::Stopped);
            }
        };
        let drain = Arc::new(drain);
        self.pending.insert(authorization.clone(), drain.clone());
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

    pub fn take(
        &mut self,
        wire: &OwnerAcpWire,
        session: String,
        authorization: DispatchAuthorization,
        expired: bool,
    ) -> DispatchResult {
        let waiting = self.pending.remove(&authorization);
        let drain = if expired {
            CancelDrainReport::Expired {
                pending: waiting.map_or_else(Vec::new, |waiting| waiting.pending_responses()),
            }
        } else {
            CancelDrainReport::Drained
        };
        if wire.offer_cancel(authorization.clone(), session).is_err() {
            return DispatchResult::DefinitelyUnsent(authorization);
        }
        match wire.take(&authorization) {
            Ok(
                DispatchResult::Taken(authorization) | DispatchResult::AlreadyTaken(authorization),
            ) => DispatchResult::CancelTaken {
                authorization,
                drain,
            },
            Ok(other) => other,
            Err(_) => {
                let _rejected = wire.revoke(&authorization);
                DispatchResult::DefinitelyUnsent(authorization)
            }
        }
    }

    pub fn discard(&mut self, authorization: &DispatchAuthorization) {
        self.pending.remove(authorization);
    }
}
