//! A harness reserves the reply before transferring custody of the drain.
mod cancel_wait_machine;
pub use cancel_wait_machine::{
    CancelWaitEvent, CancelWaitMachine, CancelWaitRefusal, CancelWaitState,
};
use std::{collections::BTreeMap, sync::Arc};
use switchboard_harness_contracts::{
    CancelDrainReport, CancelDrainWait, CancelReservationRefusal, DispatchAuthorization,
    PendingTurnResponse, ReplyAdmission, ReservedWorkReply, WorkReply, WriterState,
};

pub enum CancelWaitBegin<D> {
    Waiting {
        completion: ReservedWorkReply,
        drain: Arc<D>,
    },
    Refused(CancelReservationRefusal),
}
pub struct CancelWaitTable<D> {
    pending: BTreeMap<DispatchAuthorization, Arc<D>>,
}
impl<D> Default for CancelWaitTable<D> {
    fn default() -> Self {
        Self::new()
    }
}
impl<D> CancelWaitTable<D> {
    pub fn new() -> Self {
        Self {
            pending: BTreeMap::new(),
        }
    }
    pub fn state_of(&self, authorization: &DispatchAuthorization) -> CancelWaitState {
        if self.pending.contains_key(authorization) {
            CancelWaitState::Pending
        } else {
            CancelWaitState::Absent
        }
    }
    pub fn begin(
        &mut self,
        authorization: DispatchAuthorization,
        drain: D,
        reserve_reply: &mut dyn FnMut() -> ReplyAdmission<WorkReply>,
    ) -> CancelWaitBegin<D> {
        let completion = match reserve_reply() {
            ReplyAdmission::Reserved(reply) => reply,
            ReplyAdmission::Refused(WriterState::Full) => {
                return CancelWaitBegin::Refused(CancelReservationRefusal::Full);
            }
            ReplyAdmission::Refused(WriterState::Stopped) => {
                return CancelWaitBegin::Refused(CancelReservationRefusal::Stopped);
            }
        };
        let next = CancelWaitMachine::reduce(self.state_of(&authorization), CancelWaitEvent::Begin);
        debug_assert_eq!(next, Ok(CancelWaitState::Pending));
        let drain = Arc::new(drain);
        self.pending.insert(authorization, Arc::clone(&drain));
        CancelWaitBegin::Waiting { completion, drain }
    }

    pub fn take_report(
        &mut self,
        authorization: &DispatchAuthorization,
        wait: CancelDrainWait,
        pending_responses: impl FnOnce(&D) -> Vec<PendingTurnResponse>,
    ) -> CancelDrainReport {
        let waiting =
            match CancelWaitMachine::reduce(self.state_of(authorization), CancelWaitEvent::Take) {
                Ok(CancelWaitState::Absent) => self.pending.remove(authorization),
                Err(CancelWaitRefusal::NotPending) | Ok(CancelWaitState::Pending) => None,
            };
        match wait {
            CancelDrainWait::Drained => CancelDrainReport::Drained,
            CancelDrainWait::Expired => CancelDrainReport::Expired {
                pending: waiting.as_deref().map_or_else(Vec::new, pending_responses),
            },
        }
    }
    pub fn discard(&mut self, authorization: &DispatchAuthorization) -> bool {
        CancelWaitMachine::reduce(self.state_of(authorization), CancelWaitEvent::Discard)
            == Ok(CancelWaitState::Absent)
            && self.pending.remove(authorization).is_some()
    }
}

#[cfg(test)]
#[path = "cancel_wait_table_test.rs"]
mod tests;

#[cfg(test)]
#[path = "cancel_wait_model_test.rs"]
mod model_tests;
