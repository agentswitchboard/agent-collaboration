//! Turn-cancellation drain handle owning policy stop reservation and response barrier drainage.

use std::sync::{Arc, atomic::Ordering};

use switchboard_harness_contracts::PendingTurnResponse;
use switchboard_harness_contracts::{ExactTurn, StopRequestsCause};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

use crate::{
    HarnessRequestPayloads, HarnessRequestPolicy,
    approval_response_barrier::{PermissionResponseBarrier, PolicyStop},
};

pub struct OwnerApprovalDrain<P: HarnessRequestPayloads> {
    pub(crate) turn: ExactTurn,
    pub(crate) cancelling: CancellationToken,
    pub(crate) approval: Arc<P::Context>,
    pub(crate) request_policy: Arc<HarnessRequestPolicy<P>>,
    pub(crate) responses: Arc<PermissionResponseBarrier>,
    pub(crate) stop: Arc<PolicyStop>,
    pub(crate) tasks: TaskTracker,
}

impl<P: HarnessRequestPayloads> OwnerApprovalDrain<P> {
    pub(crate) fn mark_cancelling(&self) {
        self.cancelling.cancel();
    }

    pub async fn settle_pending_approvals(&self) {
        if let Some(reservation) = self.reserve_policy_stop(false) {
            self.spawn_policy_stop(reservation, StopRequestsCause::TurnCancelled);
        }
        tokio::select! {
            () = self.stop.finished.cancelled() => {}
            () = self.responses.ended() => {}
        }
        self.responses.wait_drained().await;
    }

    pub(crate) fn reserve_policy_stop(
        &self,
        had_pending_at_close: bool,
    ) -> Option<TaskTrackerToken> {
        self.responses
            .reserve_stop(had_pending_at_close, || {
                (!self.stop.started.swap(true, Ordering::Relaxed)).then(|| self.tasks.token())
            })
            .flatten()
    }

    pub(crate) fn spawn_policy_stop(
        &self,
        reservation: TaskTrackerToken,
        cause: StopRequestsCause,
    ) {
        let policy = Arc::clone(&self.request_policy);
        let context = Arc::clone(&self.approval);
        let turn = self.turn;
        let finished = self.stop.finished.clone().drop_guard();
        let responses = Arc::clone(&self.responses);
        tokio::spawn(async move {
            let _tracked = reservation;
            policy.stop_all(context.as_ref().clone(), turn, cause).await;
            drop(finished);
            responses.wait_drained().await;
        });
    }

    #[must_use]
    pub fn pending_responses(&self) -> Vec<PendingTurnResponse> {
        self.responses.pending_responses()
    }
}
