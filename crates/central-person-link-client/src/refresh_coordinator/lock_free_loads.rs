//! The Keychain loads that callers make without the refresh lock.
//!
//! They run beside the coordinator's one flight, so a caller with a usable saved token never
//! waits for a refresh. Nothing can stop a load's thread, so each load stays here until its
//! thread returns, also when its caller stopped waiting.

use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct LockFreeLoads(BTreeMap<u64, LoadCaller>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoadCaller {
    MayStillTakeTheAnswer,
    RanOutOfTime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LoadEnd {
    InTime,
    /// Its caller ran out of time first.
    Late,
}

impl LockFreeLoads {
    pub(super) fn started(&mut self, op_id: u64) {
        self.0.insert(op_id, LoadCaller::MayStillTakeTheAnswer);
    }

    /// `false` when the load already ended: its answer stands.
    pub(super) fn timed_out(&mut self, op_id: u64) -> bool {
        self.0
            .get_mut(&op_id)
            .map(|caller| *caller = LoadCaller::RanOutOfTime)
            .is_some()
    }

    /// `None` when `op_id` is not one of these loads.
    pub(super) fn ended(&mut self, op_id: u64) -> Option<LoadEnd> {
        self.0.remove(&op_id).map(|caller| match caller {
            LoadCaller::MayStillTakeTheAnswer => LoadEnd::InTime,
            LoadCaller::RanOutOfTime => LoadEnd::Late,
        })
    }

    pub(super) fn all_ended(&self) -> bool {
        self.0.is_empty()
    }
}
