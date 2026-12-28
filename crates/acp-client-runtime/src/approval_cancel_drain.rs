//! Per-owner executor for an exact turn's outstanding ACP responses.

#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use switchboard_harness_contracts::{CancelDrainReport, CancelReservationRefusal};

use provider_session_machines::session_owner::{DispatchAuthorization, DispatchResult};
#[cfg(test)]
use switchboard_harness_contracts::CancelDrainWait;
#[cfg(test)]
use switchboard_harness_contracts::{CancelDrainStart, ReplyAdmission, WorkReply};
#[cfg(test)]
use tokio_util::task::TaskTracker;

#[cfg(test)]
use crate::OwnerApprovalBindings;
use crate::{approval_bridge::ConnectionApprovalScope, owner_wire::OwnerAcpWire};
#[cfg(test)]
use tokio_util::sync::CancellationToken;

#[cfg(test)]
#[path = "approval_turn_cancellation_test.rs"]
mod tests;

pub(crate) type OwnerCancelDrainExecutor<P> =
    switchboard_harness_approval_custody::OwnerCancelDrainExecutor<P, ConnectionApprovalScope>;

pub(crate) fn send_after_drain(
    wire: &OwnerAcpWire,
    session: String,
    authorization: DispatchAuthorization,
    drain: switchboard_harness_contracts::CancelDrainReport,
) -> DispatchResult {
    if wire.offer_cancel(authorization.clone(), session).is_err() {
        return DispatchResult::DefinitelyUnsent(authorization);
    }
    match wire.take(&authorization) {
        Ok(DispatchResult::Taken(authorization) | DispatchResult::AlreadyTaken(authorization)) => {
            DispatchResult::CancelTaken {
                authorization,
                drain,
            }
        }
        Ok(other) => other,
        Err(_) => {
            let _rejected = wire.revoke(&authorization);
            DispatchResult::DefinitelyUnsent(authorization)
        }
    }
}
