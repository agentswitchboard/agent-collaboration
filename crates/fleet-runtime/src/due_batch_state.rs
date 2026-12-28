//! Per-runtime observations. The drain claim lives in fleet-engine.
#[cfg(feature = "test-support")]
use std::sync::{Mutex, PoisonError};

#[cfg(feature = "test-support")]
#[derive(Default)]
struct ReplyDrainOrder {
    discoveries_started: usize,
    discoveries_at_each_reply: Vec<usize>,
}

#[derive(Default)]
pub struct DueBatchState {
    #[cfg(feature = "test-support")]
    reply_order: Mutex<ReplyDrainOrder>,
    #[cfg(feature = "test-support")]
    unit_starts: Mutex<Vec<DueUnitStart>>,
    #[cfg(feature = "test-support")]
    batch_starts: Mutex<Vec<i64>>,
}

/// Test-support receipt of one due unit, in visit order.
#[cfg(feature = "test-support")]
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DueUnitStart {
    pub batch_start_unix_millis: i64,
    pub machine_kind: String,
    pub subject_key: String,
}

impl DueBatchState {
    #[cfg(feature = "test-support")]
    pub fn record_discovery_start(&self) {
        self.reply_order
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .discoveries_started += 1;
    }

    #[cfg(feature = "test-support")]
    pub fn record_reply_accepted(&self) {
        let mut order = self
            .reply_order
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let discoveries_started = order.discoveries_started;
        order.discoveries_at_each_reply.push(discoveries_started);
    }

    #[cfg(feature = "test-support")]
    pub fn discoveries_at_each_reply(&self) -> Vec<usize> {
        self.reply_order
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .discoveries_at_each_reply
            .clone()
    }

    #[cfg(feature = "test-support")]
    pub fn record_batch_start(&self, milliseconds: i64) {
        self.batch_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(milliseconds);
    }

    #[cfg(feature = "test-support")]
    pub fn record_unit_start(&self, start: DueUnitStart) {
        self.unit_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(start);
    }

    #[cfg(feature = "test-support")]
    pub fn batch_starts(&self) -> Vec<i64> {
        self.batch_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[cfg(feature = "test-support")]
    pub fn unit_starts(&self) -> Vec<DueUnitStart> {
        self.unit_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
