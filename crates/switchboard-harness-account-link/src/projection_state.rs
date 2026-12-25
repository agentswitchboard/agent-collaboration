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
#[derive(Default)]
pub(crate) struct SyncQueue {
    pub(crate) pending: Mutex<BTreeMap<Kind, VecDeque<Batch>>>,
    pub(crate) reports: Mutex<BTreeMap<(Kind, WorkspaceId), oneshot::Receiver<()>>>,
}
