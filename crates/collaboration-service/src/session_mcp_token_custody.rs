//! Generation-scoped Hop 1 MCP bearer token custody for session creation and restore lifecycles.
//!
//! Keeps pending-to-bound settlement and generation-scoped lease revocation in
//! `collaboration-service` so the Host composition layer remains thin wiring (R004).

use std::{collections::HashMap, io, path::PathBuf, sync::Arc};

use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use zeroize::Zeroizing;

use crate::{PendingMcpTokenGuard, SessionMcpTokenLease, SessionMcpTokenRegistry};

/// Prepared per-session Hop 1 credential material ready to hand to an ACP open request.
pub struct PreparedMcpCredential {
    pub bearer_token: Zeroizing<String>,
    pub stdio_token_file: Option<PathBuf>,
}

/// Custody handle for a pending create operation's Hop 1 bearer token.
///
/// Dropping this handle without settling to `Some(session)` revokes the pending
/// credential and unlinks any `0600` stdio token file automatically.
pub struct PendingCreateTokenCustody {
    guard: Option<PendingMcpTokenGuard>,
    bearer_token: Option<Zeroizing<String>>,
}

impl PendingCreateTokenCustody {
    /// Mints a `PendingBind` token when a registry is configured.
    pub fn mint_for_create(
        registry: Option<&Arc<SessionMcpTokenRegistry>>,
        endpoint: EndpointRef,
        operation_id: OperationId,
    ) -> io::Result<(Option<PreparedMcpCredential>, Self)> {
        let Some(registry) = registry else {
            return Ok((
                None,
                Self {
                    guard: None,
                    bearer_token: None,
                },
            ));
        };
        let pending = registry.mint_pending(endpoint, operation_id, registry.stdio_token_dir())?;
        let (handle, bearer_token, stdio_token_file) = pending.into_parts();
        Ok((
            Some(PreparedMcpCredential {
                bearer_token: bearer_token.clone(),
                stdio_token_file,
            }),
            Self {
                guard: Some(PendingMcpTokenGuard::new(Arc::clone(registry), handle)),
                bearer_token: Some(bearer_token),
            },
        ))
    }

    /// Settles create custody according to whether activation retains a live session:
    /// binds and returns the active lease when `retains_live_session` is `true`, or
    /// revokes the pending credential immediately when `false`.
    pub fn settle_for_activation(
        self,
        target: SessionRef,
        retains_live_session: bool,
    ) -> Option<SessionMcpTokenLease> {
        self.settle(retains_live_session.then_some(target))
    }

    /// Settles create custody: binds on an active created session, or revokes immediately on failure.
    pub fn settle(self, active_session: Option<SessionRef>) -> Option<SessionMcpTokenLease> {
        let guard = self.guard?;
        let session = active_session?;
        let bearer_token = self.bearer_token?;
        guard.bind_lease_with_token(session, bearer_token.as_str())
    }
}

/// Generation-scoped Hop 1 token lease custody for one `SessionOwnerExecution`.
///
/// Tracks each provider-run generation's exact `SessionMcpTokenLease` so failed
/// restores, failed activations, route retirements, or owner drops revoke ONLY
/// their own generation's credential and never clobber a successor generation.
pub struct GenerationTokenCustody {
    registry: Option<Arc<SessionMcpTokenRegistry>>,
    target: SessionRef,
    leases_by_generation: HashMap<u64, SessionMcpTokenLease>,
}

impl GenerationTokenCustody {
    #[must_use]
    pub fn new(registry: Option<Arc<SessionMcpTokenRegistry>>, target: SessionRef) -> Self {
        Self {
            registry,
            target,
            leases_by_generation: HashMap::new(),
        }
    }

    /// Adopts an already-bound initial create `lease` under `generation` so retiring
    /// or losing that initial live run revokes its exact Hop 1 credential without
    /// affecting any subsequent restored generation.
    pub fn adopt_active_lease(&mut self, generation: u64, lease: SessionMcpTokenLease) {
        if let Some(previous) = self.leases_by_generation.insert(generation, lease)
            && let Some(registry) = &self.registry
        {
            registry.revoke_lease(&self.target, &previous);
        }
    }

    /// Mints a fresh bound token tied to `generation`, returning the prepared
    /// credential material plus a lease handle for async wire-failure revocation.
    pub fn mint_for_restore(
        &mut self,
        generation: u64,
    ) -> io::Result<Option<(PreparedMcpCredential, GenerationLeaseRevoker)>> {
        let Some(registry) = &self.registry else {
            return Ok(None);
        };
        let bound = registry.mint_bound(self.target.clone(), registry.stdio_token_dir())?;
        let (lease, bearer_token, stdio_token_file) = bound.into_lease_parts();
        if let Some(previous) = self.leases_by_generation.insert(generation, lease) {
            registry.revoke_lease(&self.target, &previous);
        }
        Ok(Some((
            PreparedMcpCredential {
                bearer_token,
                stdio_token_file,
            },
            GenerationLeaseRevoker {
                registry: Arc::clone(registry),
                target: self.target.clone(),
                lease,
            },
        )))
    }

    /// Revokes the exact Hop 1 credential owned by `generation` (if still active).
    pub fn revoke_generation(&mut self, generation: u64) -> bool {
        let Some(lease) = self.leases_by_generation.remove(&generation) else {
            return false;
        };
        self.registry
            .as_ref()
            .is_some_and(|registry| registry.revoke_lease(&self.target, &lease))
    }

    /// Drain every generation, including stale leases. Only one can still be bound.
    pub fn revoke_remaining(&mut self) -> bool {
        let mut revoked = false;
        if let Some(registry) = &self.registry {
            for (_, lease) in self.leases_by_generation.drain() {
                revoked |= registry.revoke_lease(&self.target, &lease);
            }
        }
        revoked
    }
}

impl Drop for GenerationTokenCustody {
    fn drop(&mut self) {
        self.revoke_remaining();
    }
}

/// Async-safe single-lease revoker handed to a restore wire callback so wire-level
/// failures revoke ONLY that attempt's lease without clobbering a successor generation.
pub struct GenerationLeaseRevoker {
    registry: Arc<SessionMcpTokenRegistry>,
    target: SessionRef,
    lease: SessionMcpTokenLease,
}

impl GenerationLeaseRevoker {
    pub fn revoke(self) -> bool {
        self.registry.revoke_lease(&self.target, &self.lease)
    }
}
