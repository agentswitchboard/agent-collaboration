use std::{
    collections::{BTreeMap, VecDeque},
    sync::Mutex,
};
use switchboard_account_contracts::AccountHarnessKind as Kind;
use tokio::sync::oneshot;
use workspace_ids::WorkspaceId;
#[derive(Clone)]
pub(crate) struct Revision {
    pub(crate) number: u32,
    pub(crate) digest: String,
}
pub(crate) type Batch = BTreeMap<WorkspaceId, Revision>;
/// One harness does this work in order. A repair writes the copy before it queues its
/// projection, so a damage found before it cannot replace the repair's result.
pub(crate) enum SyncWork {
    Project(Batch),
    /// Look again, and record each copy that is still damaged.
    RecordDamage,
}
#[derive(Default)]
pub(crate) struct SyncQueue {
    pub(crate) pending: Mutex<BTreeMap<Kind, VecDeque<SyncWork>>>,
    pub(crate) reports: Mutex<BTreeMap<(Kind, WorkspaceId), oneshot::Receiver<()>>>,
}
