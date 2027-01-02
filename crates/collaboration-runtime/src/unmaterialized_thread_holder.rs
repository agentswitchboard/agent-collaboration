//! Host-lifetime ownership of unfinished Codex creates and detached prompt drains.
use codex_acp_adapter::{
    AcpSessionBinding, CodexSessionPresence, HeldBindingCheckout, UnmaterializedBindingStore,
};
use collaboration_protocol::CodexGeneration;
use std::{
    collections::{BTreeMap, btree_map::Entry},
    sync::Mutex,
};

use tokio_util::sync::CancellationToken;

enum HeldThread {
    Ready(Box<AcpSessionBinding>),
    Busy {
        generation: CodexGeneration,
        retirement: Option<CancellationToken>,
    },
}

impl HeldThread {
    fn is_retired(&self) -> bool {
        match self {
            Self::Ready(binding) => binding.is_retired(),
            Self::Busy { retirement, .. } => retirement
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled),
        }
    }
}

#[derive(Default)]
pub struct UnmaterializedThreadHolder {
    pub(crate) wake_rescan: std::sync::Arc<tokio::sync::Notify>,
    approvals: codex_acp_adapter::CodexApprovals,
    access: Option<std::sync::Arc<dyn codex_acp_adapter::CodexSessionAccess>>,
    threads: Mutex<BTreeMap<String, HeldThread>>,
    session_presence: CodexSessionPresence,
    host_tasks: tokio_util::task::TaskTracker,
}

impl UnmaterializedThreadHolder {
    pub fn approvals(&self) -> &codex_acp_adapter::CodexApprovals {
        &self.approvals
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn session_presence(&self) -> CodexSessionPresence {
        self.session_presence.clone()
    }

    #[must_use]
    pub fn contains(&self, session_id: &str) -> bool {
        self.threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .is_some_and(|thread| !thread.is_retired())
    }

    pub fn with_managed_access(
        access: std::sync::Arc<dyn codex_acp_adapter::CodexSessionAccess>,
    ) -> Self {
        Self {
            access: Some(access),
            ..Self::default()
        }
    }

    pub(crate) fn managed_access(&self) -> Option<&dyn codex_acp_adapter::CodexSessionAccess> {
        self.access.as_deref()
    }

    pub(crate) async fn restore_managed_bearer(&self, session: &str) -> std::io::Result<()> {
        if let Some(access) = self.managed_access() {
            access.restore(session).await?;
        }
        Ok(())
    }

    /// The part of `config` that a thread of the Router needs when Codex loads it.
    pub(crate) async fn managed_thread_config(
        &self,
        session: &str,
    ) -> std::io::Result<Option<codex_acp_adapter::RouterThreadResumeConfig>> {
        let Some(access) = self.managed_access() else {
            return Ok(None);
        };
        let Some(servers) = access.thread_servers(session).await? else {
            return Ok(None);
        };
        let mut catalog =
            codex_acp_adapter::AcpSchemaCatalog::load().map_err(std::io::Error::other)?;
        servers
            .native_resume_config(&mut catalog, None)
            .await
            .map(Some)
            .map_err(std::io::Error::other)
    }

    pub fn evict_codex(&self, target: &collaboration_protocol::SessionRef) {
        if String::from(target.endpoint.endpoint_id.clone()) != "codex-local" {
            return;
        }
        let session = String::from(target.session_id.clone());
        self.threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session);
    }

    pub async fn drain_host_tasks(&self) {
        self.host_tasks.close();
        self.host_tasks.wait().await;
    }
}

/// Clears a checked-out slot if dispatch exits before it can restore or finish it.
pub(crate) struct HeldBindingCleanup<'a> {
    holder: &'a UnmaterializedThreadHolder,
    session_id: String,
    generation: CodexGeneration,
    active: bool,
}

impl<'a> HeldBindingCleanup<'a> {
    pub(crate) fn new(holder: &'a UnmaterializedThreadHolder, binding: &AcpSessionBinding) -> Self {
        Self {
            holder,
            session_id: binding.session_id().into(),
            generation: binding.generation().clone(),
            active: true,
        }
    }

    pub(crate) fn disarm(&mut self) {
        self.active = false;
    }

    pub(crate) fn finish(&mut self) {
        self.holder.finish(&self.session_id, &self.generation);
        self.disarm();
    }
}

impl Drop for HeldBindingCleanup<'_> {
    fn drop(&mut self) {
        if self.active {
            self.holder.finish(&self.session_id, &self.generation);
        }
    }
}

impl UnmaterializedBindingStore for UnmaterializedThreadHolder {
    fn codex_approvals(&self) -> Option<codex_acp_adapter::CodexApprovals> {
        Some(self.approvals.clone())
    }

    fn session_presence(&self) -> Option<CodexSessionPresence> {
        Some(self.session_presence())
    }

    fn session_access(&self) -> Option<std::sync::Arc<dyn codex_acp_adapter::CodexSessionAccess>> {
        self.access.clone()
    }

    fn hold(&self, binding: AcpSessionBinding) {
        if !binding.is_unmaterialized() {
            return;
        }
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !binding.is_retired() {
            threads.insert(
                binding.session_id().to_owned(),
                HeldThread::Ready(Box::new(binding)),
            );
        }
    }

    fn checkout(&self, session_id: &str) -> HeldBindingCheckout {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some((key, thread)) = threads.remove_entry(session_id) else {
            return HeldBindingCheckout::Missing;
        };
        if thread.is_retired() {
            return HeldBindingCheckout::Missing;
        }
        match thread {
            HeldThread::Ready(binding) => {
                threads.insert(
                    key,
                    HeldThread::Busy {
                        generation: binding.generation().clone(),
                        retirement: binding.admission_retirement().cloned(),
                    },
                );
                HeldBindingCheckout::Ready(binding)
            }
            busy @ HeldThread::Busy { .. } => {
                threads.insert(key, busy);
                HeldBindingCheckout::Busy
            }
        }
    }

    fn restore(&self, binding: AcpSessionBinding) {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Entry::Occupied(mut slot) = threads.entry(binding.session_id().to_owned())
            && matches!(slot.get(), HeldThread::Busy { generation, .. } if generation == binding.generation())
        {
            if binding.is_retired() || !binding.is_unmaterialized() {
                slot.remove();
            } else {
                slot.insert(HeldThread::Ready(Box::new(binding)));
            }
        }
    }

    fn finish(&self, session_id: &str, generation: &CodexGeneration) {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(threads.get(session_id), Some(HeldThread::Busy { generation: owner, .. }) if owner == generation)
        {
            threads.remove(session_id);
        }
    }

    fn host_tasks(&self) -> tokio_util::task::TaskTracker {
        self.host_tasks.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{UnmaterializedBindingStore, UnmaterializedThreadHolder};

    #[tokio::test]
    async fn shutdown_drains_in_flight_codex_create_task() {
        let holder = std::sync::Arc::new(UnmaterializedThreadHolder::new());
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        holder.host_tasks().spawn(async move {
            let _entered = entered_tx.send(());
            let _released = release_rx.await;
        });
        entered_rx.await.expect("create task started");
        let draining = tokio::spawn({
            let holder = std::sync::Arc::clone(&holder);
            async move { holder.drain_host_tasks().await }
        });
        tokio::task::yield_now().await;
        assert!(!draining.is_finished());
        let _released = release_tx.send(());
        draining.await.expect("create tasks drained");
    }
}
