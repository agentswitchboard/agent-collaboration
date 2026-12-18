//! SQLite work shared by foreground admission and the Host's reconciler.
//! No store guard is held while talking to Central.
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use collaboration_protocol::SessionRef;
use switchboard_message_system::{
    MACHINE_LOCAL_DATABASE,
    pending_session_admission_store::{
        NewPendingSessionAdmission, PendingSessionAdmissionRow, PendingSessionAdmissionStore,
    },
};
use tokio::sync::{Mutex, MutexGuard, Notify, OnceCell};
use workspace_ids::SessionApprovalId;

pub(crate) struct PendingAdmissionQueue {
    path: PathBuf,
    store: OnceCell<Mutex<PendingSessionAdmissionStore>>,
    pub(crate) changed: Notify,
}

impl PendingAdmissionQueue {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            path: root.join(MACHINE_LOCAL_DATABASE),
            store: OnceCell::new(),
            changed: Notify::new(),
        }
    }

    async fn store(&self) -> Result<MutexGuard<'_, PendingSessionAdmissionStore>, ()> {
        let store = self
            .store
            .get_or_try_init(|| async {
                PendingSessionAdmissionStore::open(&self.path)
                    .await
                    .map(Mutex::new)
            })
            .await
            .map_err(|_| ())?;
        Ok(store.lock().await)
    }

    pub(crate) async fn enqueue(&self, pending: NewPendingSessionAdmission, now: DateTime<Utc>) {
        if let Ok(mut store) = self.store().await
            && store.upsert(&pending, now).await.is_ok()
        {
            self.changed.notify_one();
            return;
        }
        tracing::warn!("pending session admission could not be saved for automatic retry");
    }

    pub(crate) async fn forget_session(&self, session: &SessionRef) {
        if let Ok(id) = workspace_ids::SessionId::try_from(String::from(session.session_id.clone()))
            && let Ok(mut store) = self.store().await
            && store
                .delete_by_session(
                    &id,
                    &String::from(session.endpoint.service_id.clone()),
                    &String::from(session.endpoint.endpoint_id.clone()),
                )
                .await
                .is_ok()
        {
            return;
        }
        tracing::warn!("could not remove pending work for an admitted session");
        self.changed.notify_one();
    }

    pub(crate) async fn remove(&self, approval: &SessionApprovalId) -> Result<(), ()> {
        self.store()
            .await?
            .delete_by_approval_id(approval)
            .await
            .map(|_| ())
            .map_err(|_| ())
    }

    pub(crate) async fn unexpired(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<PendingSessionAdmissionRow>, ()> {
        let mut store = self.store().await?;
        store.prune_expired(now).await.map_err(|_| ())?;
        store.list().await.map_err(|_| ())
    }

    /// A foreground admission can replace the card while a background check is in flight.
    pub(crate) async fn is_current(&self, row: &PendingSessionAdmissionRow) -> Result<bool, ()> {
        let rows = self.store().await?.list().await.map_err(|_| ())?;
        Ok(rows.iter().any(|current| {
            current.pending_admission_id == row.pending_admission_id
                && current.approval_id == row.approval_id
        }))
    }
}
