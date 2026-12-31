//! Bind the local operator and delivery worker to the same enrollment and shutdown.
use claude_code_peer_messaging::ClaudeCodeSessionRegistry;
use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock, Weak},
};
use switchboard_credentials_store::{
    CredentialsStore, SessionCredentialStoreError, StoredCredentialHarness, StoredRexPane,
};
use switchboard_message_custody::fallback_nudge::FallbackNudgePort;
use switchboard_rex_delivery::{
    binding_registry::RexBindingRegistry,
    cli_adapter::CliRexDeliveryAdapter,
    domain::{OpenChat, RexFallbackConfig, RexInteractiveHarness, SavedRexPane},
    ports::{
        AdmittedSessionLookupError, AdmittedSessionLookupPort, BoxFuture, LoadedRexPanes,
        OpenChatPort, RexBindingStoreError, RexBindingStorePort, RexSessionKind,
    },
    ps_incarnation::PsProcessIncarnationAdapter,
    registrar::{RexBindingRegistrar, RexServices},
    worker::RexFallbackNudgeWorker,
};
use switchboard_session_registration::{InteractiveHarness, InteractiveSessionCredentials};
use tokio::sync::Mutex;
use workspace_ids::{MachineId, SessionRef};

struct LocalAdmission {
    sessions: Weak<OnceLock<InteractiveSessionCredentials>>,
}
impl AdmittedSessionLookupPort for LocalAdmission {
    fn is_admitted_interactive_session<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<bool, AdmittedSessionLookupError>> {
        Box::pin(async move {
            Ok(self.session_kind(session, harness).await? == RexSessionKind::InteractiveAdmitted)
        })
    }
    fn session_kind<'a>(
        &'a self,
        session: &'a SessionRef,
        harness: RexInteractiveHarness,
    ) -> BoxFuture<'a, Result<RexSessionKind, AdmittedSessionLookupError>> {
        use switchboard_session_registration::LocalSessionKind;
        Box::pin(async move {
            let sessions = self.sessions.upgrade().ok_or(AdmittedSessionLookupError)?;
            let harness = match harness {
                RexInteractiveHarness::Antigravity => InteractiveHarness::Antigravity,
                RexInteractiveHarness::Claude => InteractiveHarness::Claude,
                RexInteractiveHarness::Codex => InteractiveHarness::Codex,
                RexInteractiveHarness::Cursor => InteractiveHarness::Cursor,
            };
            sessions
                .get()
                .ok_or(AdmittedSessionLookupError)?
                .local_session_kind(session, harness)
                .await
                .map(|kind| match kind {
                    LocalSessionKind::InteractiveAdmitted => RexSessionKind::InteractiveAdmitted,
                    LocalSessionKind::Managed => RexSessionKind::Managed,
                    LocalSessionKind::NotKnown => RexSessionKind::NotKnown,
                })
                .map_err(|_| AdmittedSessionLookupError)
        })
    }
}

/// Claude writes the chat of each of its runs to its own session file, also after `/clear` and
/// `/resume`. The other programs tell nobody.
struct ProgramsOwnRecords {
    claude: Arc<ClaudeCodeSessionRegistry>,
}
impl OpenChatPort for ProgramsOwnRecords {
    fn open_chat(
        &self,
        harness: RexInteractiveHarness,
        pid: i32,
        started_at_ms: i64,
    ) -> BoxFuture<'_, OpenChat> {
        Box::pin(std::future::ready(match harness {
            RexInteractiveHarness::Claude => u32::try_from(pid)
                .ok()
                .and_then(|pid| self.claude.open_session_of_run(pid, started_at_ms))
                .and_then(|session| String::from(session).parse().ok())
                .map_or(OpenChat::NoAnswer, OpenChat::Is),
            RexInteractiveHarness::Antigravity
            | RexInteractiveHarness::Codex
            | RexInteractiveHarness::Cursor => OpenChat::NeverTold,
        }))
    }
}

/// Keeps the panes beside the chats' credentials.
struct SavedPanes {
    credentials: Weak<Mutex<CredentialsStore>>,
}
impl SavedPanes {
    fn store(&self) -> Result<Arc<Mutex<CredentialsStore>>, RexBindingStoreError> {
        self.credentials
            .upgrade()
            .ok_or_else(|| RexBindingStoreError("the credentials store is closed".into()))
    }
}
fn unsaved(error: SessionCredentialStoreError) -> RexBindingStoreError {
    RexBindingStoreError(error.to_string())
}
impl RexBindingStorePort for SavedPanes {
    fn load(&self) -> BoxFuture<'_, Result<LoadedRexPanes, RexBindingStoreError>> {
        Box::pin(async move {
            let stored = self
                .store()?
                .lock()
                .await
                .rex_panes()
                .await
                .map_err(unsaved)?;
            if stored.unreadable > 0 {
                tracing::warn!(rows = stored.unreadable, "saved Rex panes are not readable");
            }
            let panes = stored
                .panes
                .into_iter()
                .map(|pane| {
                    let saved = SavedRexPane {
                        binding_id: pane.binding_id,
                        harness: match pane.agent_program {
                            StoredCredentialHarness::Antigravity => {
                                RexInteractiveHarness::Antigravity
                            }
                            StoredCredentialHarness::Claude => RexInteractiveHarness::Claude,
                            StoredCredentialHarness::Codex => RexInteractiveHarness::Codex,
                            StoredCredentialHarness::Cursor => RexInteractiveHarness::Cursor,
                        },
                        server: pane.rex_server,
                        block: pane.rex_block_id,
                        rex_session_id: pane.rex_session_id,
                        rex_instance_id: pane.rex_instance_id,
                        harness_pid: pane.program_pid,
                        harness_started_at_ms: pane.program_started_at_ms,
                        program_name: pane.program_name,
                        bound_at_ms: pane.bound_at_ms,
                    };
                    (pane.session, saved)
                })
                .collect();
            Ok(LoadedRexPanes {
                panes,
                unreadable: stored.unreadable,
            })
        })
    }
    fn save<'a>(
        &'a self,
        session: &'a SessionRef,
        pane: SavedRexPane,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>> {
        Box::pin(async move {
            let stored = StoredRexPane {
                binding_id: pane.binding_id,
                session: session.clone(),
                agent_program: match pane.harness {
                    RexInteractiveHarness::Antigravity => StoredCredentialHarness::Antigravity,
                    RexInteractiveHarness::Claude => StoredCredentialHarness::Claude,
                    RexInteractiveHarness::Codex => StoredCredentialHarness::Codex,
                    RexInteractiveHarness::Cursor => StoredCredentialHarness::Cursor,
                },
                rex_server: pane.server,
                rex_block_id: pane.block,
                rex_session_id: pane.rex_session_id,
                rex_instance_id: pane.rex_instance_id,
                program_pid: pane.harness_pid,
                program_started_at_ms: pane.harness_started_at_ms,
                program_name: pane.program_name,
                bound_at_ms: pane.bound_at_ms,
            };
            let store = self.store()?;
            let mut store = store.lock().await;
            store.save_rex_pane(&stored).await.map_err(unsaved)
        })
    }
    fn is_saved(&self, binding: uuid::Uuid) -> BoxFuture<'_, Result<bool, RexBindingStoreError>> {
        Box::pin(async move {
            let store = self.store()?;
            let mut store = store.lock().await;
            store.is_rex_pane_saved(binding).await.map_err(unsaved)
        })
    }
    fn remove<'a>(
        &'a self,
        _: &'a SessionRef,
        binding: uuid::Uuid,
    ) -> BoxFuture<'a, Result<(), RexBindingStoreError>> {
        Box::pin(async move {
            let store = self.store()?;
            let mut store = store.lock().await;
            store.remove_rex_pane(binding).await.map_err(unsaved)?;
            Ok(())
        })
    }
}

#[derive(Clone)]
pub(crate) struct RexHostBinding {
    pub(crate) machine: MachineId,
    pub(crate) registrar: RexBindingRegistrar,
    /// Only while messages to chats in Rex are switched on.
    pub(crate) fallback: Option<Arc<dyn FallbackNudgePort>>,
}
/// Composed on every enrolled Mac, so that a chat in Rex learns why no message reaches it even
/// while the setting is off.
pub(crate) fn compose_rex(
    root: &Path,
    machine: Option<&MachineId>,
    sessions: Weak<OnceLock<InteractiveSessionCredentials>>,
    credentials: &Arc<Mutex<CredentialsStore>>,
    claude: Arc<ClaudeCodeSessionRegistry>,
    clock: Arc<dyn router_clock::RuntimeClock>,
    shutdown: tokio_util::sync::CancellationToken,
) -> io::Result<Option<RexHostBinding>> {
    let config = crate::router_settings::read_router_settings_section::<RexFallbackConfig>(
        root,
        crate::RouterSettingsSection::RexFallback,
    )
    .map_err(io::Error::other)?
    .value
    .unwrap_or_default();
    let Some(machine) = machine else {
        return Ok(None);
    };
    let enabled = config.enabled;
    let services = RexServices {
        nudge_enabled: enabled,
        registry: RexBindingRegistry::new(Arc::new(SavedPanes {
            credentials: Arc::downgrade(credentials),
        })),
        delivery: Arc::new(CliRexDeliveryAdapter::new(
            clock.clone(),
            config.rex_binary_path.clone(),
            std::env::home_dir(),
        )),
        process: Arc::new(PsProcessIncarnationAdapter(clock.clone())),
        admission: Arc::new(LocalAdmission { sessions }),
        open_chat: Arc::new(ProgramsOwnRecords { claude }),
        clock,
    };
    let fallback = enabled.then(|| -> Arc<dyn FallbackNudgePort> {
        let (fallback, worker) = RexFallbackNudgeWorker::new(services.clone(), config);
        tokio::spawn(worker.run(shutdown));
        fallback
    });
    Ok(Some(RexHostBinding {
        machine: machine.clone(),
        registrar: RexBindingRegistrar { services },
        fallback,
    }))
}

#[cfg(test)]
#[path = "rex_composition_test.rs"]
mod tests;
