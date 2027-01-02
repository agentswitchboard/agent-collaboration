//! Translate Claude's registry and socket observations into the runtime's terminal ports.
use super::CentralKeepWarmPolicyResolver;
use claude_code_peer_messaging::{
    ClaudeCodePeerSocket, ClaudeCodeSessionRegistry, PeerSessionLookup, PeerSessionStatus,
    PeerSessionSummary, PeerSocketWriteOutcome,
};
use collaboration_runtime::provider_cache_warm::{
    TerminalClaudePeerPort, TerminalClaudeWarmCoordinator, TerminalKeepWarmPolicyPort,
    TerminalPeerSnapshot, TerminalPeerStatus, TerminalWarmPolicyLookup, TerminalWarmWriteOutcome,
    WarmChangeScope,
};
use futures_util::{future::BoxFuture, stream::BoxStream};
use router_clock::RuntimeClock;
use std::sync::{Arc, Mutex};
use switchboard_session_registration::WakeSessionProof;

pub(crate) fn terminal_coordinator(
    registry: Arc<ClaudeCodeSessionRegistry>,
    clock: Arc<dyn RuntimeClock>,
    resolver: Arc<CentralKeepWarmPolicyResolver>,
    proof: WakeSessionProof,
) -> TerminalClaudeWarmCoordinator {
    TerminalClaudeWarmCoordinator::new(
        Arc::new(ClaudePeers::new(registry)),
        Arc::new(TerminalPolicy { resolver, proof }),
        clock,
    )
}

struct TerminalPolicy {
    resolver: Arc<CentralKeepWarmPolicyResolver>,
    proof: WakeSessionProof,
}

impl TerminalKeepWarmPolicyPort for TerminalPolicy {
    fn owed_retry_wake(&self) -> Option<BoxStream<'static, ()>> {
        collaboration_runtime::provider_cache_warm::WarmPolicyResolver::owed_retry_wake(
            self.resolver.as_ref(),
        )
    }

    fn changes(&self) -> BoxStream<'static, Option<WarmChangeScope>> {
        self.resolver.terminal_changes()
    }

    fn terminal_policy(&self, session_id: String) -> BoxFuture<'_, TerminalWarmPolicyLookup> {
        Box::pin(async move {
            self.resolver
                .terminal_policy(&self.proof, &session_id)
                .await
        })
    }
}

struct ClaudePeers {
    registry: Arc<ClaudeCodeSessionRegistry>,
    socket: ClaudeCodePeerSocket,
    // The coordinator scans serially. Retain its snapshot across the Central lookup.
    observed: Mutex<Vec<TerminalPeerSnapshot>>,
}

impl ClaudePeers {
    fn new(registry: Arc<ClaudeCodeSessionRegistry>) -> Self {
        Self {
            socket: ClaudeCodePeerSocket::new(registry.directory().to_owned()),
            registry,
            observed: Mutex::default(),
        }
    }
}

fn snapshot(peer: PeerSessionSummary) -> Option<TerminalPeerSnapshot> {
    if peer.entrypoint != "cli" || peer.kind != "interactive" {
        return None;
    }
    Some(TerminalPeerSnapshot {
        session_id: peer.session_id.into(),
        started_at: peer.started_at,
        status_updated_at: peer.status_updated_at,
        status: match peer.status {
            PeerSessionStatus::Idle => TerminalPeerStatus::Idle,
            PeerSessionStatus::Busy => TerminalPeerStatus::Busy,
            PeerSessionStatus::Waiting
            | PeerSessionStatus::Shell
            | PeerSessionStatus::Unreported
            | PeerSessionStatus::Other(_) => TerminalPeerStatus::Other,
        },
    })
}

impl TerminalClaudePeerPort for ClaudePeers {
    fn last_activity_was_idle_compaction(&self, session_id: &str) -> BoxFuture<'_, bool> {
        let root = self.registry.directory().parent();
        let projects = root.map(|dir| dir.join("projects"));
        Box::pin(
            collaboration_runtime::provider_cache_warm::last_activity_was_idle_compaction(
                projects,
                session_id.to_owned(),
            ),
        )
    }

    fn live_interactive_cli_sessions(&self) -> BoxFuture<'_, Option<Vec<TerminalPeerSnapshot>>> {
        let registry = self.registry.clone();
        Box::pin(async move {
            let inventory = tokio::task::spawn_blocking(move || registry.live_sessions())
                .await
                .ok()?
                .ok()?;
            let peers: Vec<_> = inventory
                .sessions
                .into_iter()
                .filter_map(snapshot)
                .collect();
            self.observed.lock().ok()?.clone_from(&peers);
            Some(peers)
        })
    }

    fn write_warm_if_idle(
        &self,
        session_id: String,
        text: String,
    ) -> BoxFuture<'_, TerminalWarmWriteOutcome> {
        let registry = self.registry.clone();
        let observed = self
            .observed
            .lock()
            .ok()
            .and_then(|peers| peers.iter().find(|p| p.session_id == session_id).cloned());
        Box::pin(async move {
            let result = tokio::task::spawn_blocking(move || {
                let expected = observed?;
                let session = session_id.try_into().ok()?;
                let current = registry
                    .live_sessions()
                    .ok()?
                    .sessions
                    .into_iter()
                    .find(|entry| entry.session_id == session)?;
                if expected.status != TerminalPeerStatus::Idle || snapshot(current)? != expected {
                    return None;
                }
                registry.lookup(&session).ok()
            })
            .await;
            let Ok(Some(PeerSessionLookup::Writable(current))) = result else {
                return TerminalWarmWriteOutcome::Unavailable;
            };
            if current.status != PeerSessionStatus::Idle {
                return TerminalWarmWriteOutcome::Busy;
            }
            if matches!(
                self.socket.write_user_message(&current, &text).await,
                PeerSocketWriteOutcome::Written
            ) {
                TerminalWarmWriteOutcome::Delivered
            } else {
                TerminalWarmWriteOutcome::Unavailable
            }
        })
    }
}

#[cfg(test)]
#[path = "terminal_peer_adapter_test.rs"]
mod tests;
