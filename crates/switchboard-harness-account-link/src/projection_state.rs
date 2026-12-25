use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::AccountHarnessKind as Kind;
use tokio_util::sync::CancellationToken;
use workspace_ids::WorkspaceId;
#[derive(Clone)]
pub(crate) struct Revision {
    pub(crate) number: u32,
    pub(crate) digest: String,
}
pub(crate) type Batch = BTreeMap<WorkspaceId, Revision>;
#[derive(Default)]
pub(crate) struct SyncQueue {
    pub(crate) pending: Mutex<BTreeMap<Kind, Batch>>,
    pub(crate) reports: Mutex<BTreeMap<(Kind, WorkspaceId), (u32, CancellationToken)>>,
}
