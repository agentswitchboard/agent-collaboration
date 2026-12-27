//! Read-only custody evidence for exact Codex thread IDs.

use codex_acp_adapter::CodexSessionPresence;
use codex_native_integration::{NativeOperation, NativeProtocolConnection, StoredThreadCatalog};
use collaboration_protocol::SessionRef;
use collaboration_runtime::{
    CodexBackendDirectory, CodexBackendRefusal, CodexBackendUse, NativeAdmission,
    UnmaterializedThreadHolder,
};
use serde::Deserialize;
use serde_json::json;
use std::{path::Path, sync::Arc};
use switchboard_message_custody::recipient_sessions::{
    InventoryRead, SessionId, SessionInventory, SessionInventoryAnswer,
};

#[derive(Clone, Copy)]
enum ThreadObservation {
    Found,
    Absent,
    Incomplete,
}

impl ThreadObservation {
    const fn answer(self) -> SessionInventoryAnswer {
        match self {
            Self::Found => SessionInventoryAnswer::Complete(1),
            Self::Absent => SessionInventoryAnswer::Complete(0),
            Self::Incomplete => SessionInventoryAnswer::AtLeast(0),
        }
    }
}

/// Each list is process-wide for one Codex server of the Router (for the shared one: relay,
/// direct same-process clients and Remote Control on that process). It excludes
/// internal threads and private samples, and it cannot see a separate Codex
/// process, which is not a session of this Router.
pub struct CodexSessionInventory {
    servers: Arc<dyn CodexBackendDirectory>,
    session_presence: CodexSessionPresence,
}

impl CodexSessionInventory {
    #[must_use]
    pub fn new(
        servers: impl Into<Arc<dyn CodexBackendDirectory>>,
        unmaterialized_threads: Arc<UnmaterializedThreadHolder>,
    ) -> Self {
        Self {
            servers: servers.into(),
            session_presence: unmaterialized_threads.session_presence(),
        }
    }

    fn has_binding(&self, session_id: &SessionId) -> bool {
        collaboration_protocol::SessionId::try_from(session_id.as_str().to_owned())
            .is_ok_and(|native_id| self.session_presence.contains(&native_id))
    }

    async fn lookup(&self, session_id: &SessionId) -> ThreadObservation {
        if self.has_binding(session_id) {
            return ThreadObservation::Found;
        }
        let stored = self.lookup_stored(session_id).await;
        if matches!(stored, ThreadObservation::Found) || self.has_binding(session_id) {
            return ThreadObservation::Found;
        }
        // Codex's ThreadId::from_string uses Uuid::parse_str for native IDs.
        if uuid::Uuid::parse_str(session_id.as_str()).is_err() {
            return stored;
        }

        let Ok(native_id) = session_id.as_str().to_owned().try_into() else {
            return stored;
        };
        let target = SessionRef {
            endpoint: self.servers.shared().endpoint.clone(),
            session_id: native_id,
        };
        let server = self.servers.for_session(&target, CodexBackendUse::Observe);
        let admission = match server.await {
            Ok(server) => server.gate.acquire(),
            // A stopped server has nothing loaded, so the catalogues are the whole answer.
            Err(CodexBackendRefusal::NotRunning | CodexBackendRefusal::Starting) => return stored,
            Err(CodexBackendRefusal::Account(_) | CodexBackendRefusal::Unavailable) => {
                return ThreadObservation::Incomplete;
            }
        };
        let Ok(admission) = admission else {
            return ThreadObservation::Incomplete;
        };
        let retired = admission.retirement();
        let observation = tokio::select! {
            biased;
            () = retired.cancelled() => ThreadObservation::Incomplete,
            observation = self.lookup_under_admission(session_id, &admission) => observation,
        };
        if retired.is_cancelled() {
            ThreadObservation::Incomplete
        } else {
            observation
        }
    }

    async fn lookup_under_admission(
        &self,
        session_id: &SessionId,
        admission: &NativeAdmission,
    ) -> ThreadObservation {
        match lookup_loaded(session_id, admission).await {
            ThreadObservation::Absent => {
                // The thread may have materialized and unloaded after the
                // first catalogue read. Recheck both views after the list.
                let stored_after_list = self.lookup_stored(session_id).await;
                if self.has_binding(session_id) {
                    ThreadObservation::Found
                } else {
                    stored_after_list
                }
            }
            observed => observed,
        }
    }

    /// Look in every Codex folder. One that cannot be read hides what the others lack.
    async fn lookup_stored(&self, session_id: &SessionId) -> ThreadObservation {
        let Ok(catalogues) = self.servers.catalogues().await else {
            return ThreadObservation::Incomplete;
        };
        let mut seen = ThreadObservation::Absent;
        for catalogue in catalogues {
            match lookup_catalogue(&catalogue.codex_home, session_id).await {
                ThreadObservation::Found => return ThreadObservation::Found,
                ThreadObservation::Incomplete => seen = ThreadObservation::Incomplete,
                ThreadObservation::Absent => {}
            }
        }
        seen
    }
}

async fn lookup_catalogue(codex_home: &Path, session_id: &SessionId) -> ThreadObservation {
    match tokio::fs::try_exists(codex_home.join("state_5.sqlite")).await {
        Ok(false) => return ThreadObservation::Absent,
        Ok(true) => {}
        Err(_) => return ThreadObservation::Incomplete,
    }
    let Ok(catalog) = StoredThreadCatalog::open_for_recipient_lookup(codex_home).await else {
        return ThreadObservation::Incomplete;
    };
    let found = catalog.contains_active_thread(session_id.as_str()).await;
    catalog.close().await;
    match found {
        Ok(true) => ThreadObservation::Found,
        Ok(false) => ThreadObservation::Absent,
        Err(_) => ThreadObservation::Incomplete,
    }
}

impl SessionInventory for CodexSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> InventoryRead<'lookup> {
        Box::pin(async move { self.lookup(session_id).await.answer() })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoadedThreads {
    data: Vec<String>,
    next_cursor: Option<String>,
}

async fn lookup_loaded(session_id: &SessionId, admission: &NativeAdmission) -> ThreadObservation {
    let Some(schemas) = admission.schemas() else {
        return ThreadObservation::Incomplete;
    };
    let Ok(mut native) = NativeProtocolConnection::connect(admission.backend_path()).await else {
        return ThreadObservation::Incomplete;
    };
    let Ok(page) = native
        .request_validated(&schemas, NativeOperation::ListLoadedThreads, json!({}))
        .await
    else {
        return ThreadObservation::Incomplete;
    };
    let Ok(page) = serde_json::from_value::<LoadedThreads>(page) else {
        return ThreadObservation::Incomplete;
    };
    if page.next_cursor.is_some()
        || page
            .data
            .iter()
            .any(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return ThreadObservation::Incomplete;
    }
    if page.data.iter().any(|id| id == session_id.as_str()) {
        ThreadObservation::Found
    } else {
        ThreadObservation::Absent
    }
}

#[cfg(test)]
#[path = "recipient_codex_inventory_test.rs"]
mod tests;
