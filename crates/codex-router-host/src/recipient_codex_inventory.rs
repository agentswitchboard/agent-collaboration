//! Read-only custody evidence for exact Codex thread IDs.

use crate::recipient_inventory_readability::InventoryReadabilityLog;
use codex_acp_adapter::CodexSessionPresence;
use codex_native_integration::{NativeOperation, NativeProtocolConnection, StoredThreadCatalog};
use collaboration_runtime::{NativeAdmission, NativeGenerationGate, UnmaterializedThreadHolder};
use serde::Deserialize;
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
use switchboard_message_custody::recipient_sessions::{
    InventoryRead, SessionId, SessionInventory, SessionInventoryAnswer,
};

#[derive(Clone, Copy)]
enum ThreadObservation {
    Found,
    Absent,
    Incomplete(&'static str),
}

impl ThreadObservation {
    const fn answer(self) -> SessionInventoryAnswer {
        match self {
            Self::Found => SessionInventoryAnswer::Complete(1),
            Self::Absent => SessionInventoryAnswer::Complete(0),
            Self::Incomplete(_) => SessionInventoryAnswer::AtLeast(0),
        }
    }
}

/// The list is process-wide for this Mac's one managed Codex backend (relay,
/// direct same-process clients and Remote Control on that process). It excludes
/// internal threads and private samples, and it cannot see a separate Codex
/// process, which is not a session of this Router.
pub struct CodexSessionInventory {
    codex_home: PathBuf,
    session_presence: CodexSessionPresence,
    native_gate: NativeGenerationGate,
    stored_catalog_readability: InventoryReadabilityLog,
    app_server_readability: InventoryReadabilityLog,
}

impl CodexSessionInventory {
    #[must_use]
    pub fn new(
        codex_home: PathBuf,
        unmaterialized_threads: Arc<UnmaterializedThreadHolder>,
        native_gate: NativeGenerationGate,
    ) -> Self {
        Self {
            codex_home,
            session_presence: unmaterialized_threads.session_presence(),
            native_gate,
            stored_catalog_readability: InventoryReadabilityLog::new("codex_stored_catalog"),
            app_server_readability: InventoryReadabilityLog::new("codex_app_server"),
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

        let Ok(admission) = self.native_gate.acquire() else {
            self.app_server_readability
                .record_unreadable("app_server_unavailable");
            return ThreadObservation::Incomplete("app_server_unavailable");
        };
        let pending = self.app_server_readability.track_pending();
        let retired = admission.retirement();
        let loaded = tokio::select! {
            biased;
            () = retired.cancelled() => {
                pending.finish();
                self.app_server_readability
                    .record_unreadable("app_server_retired");
                return ThreadObservation::Incomplete("app_server_retired");
            }
            loaded = lookup_loaded(session_id, &admission) => {
                pending.finish();
                loaded
            }
        };
        if retired.is_cancelled() {
            self.app_server_readability
                .record_unreadable("app_server_retired");
            return ThreadObservation::Incomplete("app_server_retired");
        }
        match loaded {
            ThreadObservation::Found => {
                self.app_server_readability.record_readable();
                ThreadObservation::Found
            }
            ThreadObservation::Absent => {
                self.app_server_readability.record_readable();
                // The thread may have materialized and unloaded after the
                // first catalogue read. Recheck both views after the list.
                let stored_after_list = self.lookup_stored(session_id).await;
                if self.has_binding(session_id) {
                    ThreadObservation::Found
                } else {
                    stored_after_list
                }
            }
            ThreadObservation::Incomplete(failure) => {
                self.app_server_readability.record_unreadable(failure);
                ThreadObservation::Incomplete(failure)
            }
        }
    }

    async fn lookup_stored(&self, session_id: &SessionId) -> ThreadObservation {
        let pending = self.stored_catalog_readability.track_pending();
        let observation = self.lookup_stored_inner(session_id).await;
        pending.finish();
        observation
    }

    async fn lookup_stored_inner(&self, session_id: &SessionId) -> ThreadObservation {
        match tokio::fs::try_exists(self.codex_home.join("state_5.sqlite")).await {
            Ok(false) => {
                self.stored_catalog_readability.record_readable();
                return ThreadObservation::Absent;
            }
            Ok(true) => {}
            Err(_) => {
                self.stored_catalog_readability
                    .record_unreadable("stored_catalog_exists_check_failed");
                return ThreadObservation::Incomplete("stored_catalog_exists_check_failed");
            }
        }
        let Ok(catalog) = StoredThreadCatalog::open_for_recipient_lookup(&self.codex_home).await
        else {
            self.stored_catalog_readability
                .record_unreadable("stored_catalog_open_failed");
            return ThreadObservation::Incomplete("stored_catalog_open_failed");
        };
        let found = catalog.contains_active_thread(session_id.as_str()).await;
        catalog.close().await;
        match found {
            Ok(true) => {
                self.stored_catalog_readability.record_readable();
                ThreadObservation::Found
            }
            Ok(false) => {
                self.stored_catalog_readability.record_readable();
                ThreadObservation::Absent
            }
            Err(_) => {
                self.stored_catalog_readability
                    .record_unreadable("stored_catalog_query_failed");
                ThreadObservation::Incomplete("stored_catalog_query_failed")
            }
        }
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
        return ThreadObservation::Incomplete("app_server_schemas_unavailable");
    };
    let Ok(mut native) = NativeProtocolConnection::connect(admission.backend_path()).await else {
        return ThreadObservation::Incomplete("app_server_connect_failed");
    };
    let Ok(page) = native
        .request_validated(&schemas, NativeOperation::ListLoadedThreads, json!({}))
        .await
    else {
        return ThreadObservation::Incomplete("app_server_list_failed");
    };
    let Ok(page) = serde_json::from_value::<LoadedThreads>(page) else {
        return ThreadObservation::Incomplete("app_server_invalid_response");
    };
    if page.next_cursor.is_some()
        || page
            .data
            .iter()
            .any(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return ThreadObservation::Incomplete("app_server_invalid_response");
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
