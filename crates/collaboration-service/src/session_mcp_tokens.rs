//! Per-session Hop 1 MCP bearer token registry and stdio token-file custody.
//!
//! Plaintext tokens are 256-bit CSPRNG values prefixed with `sb_mcp_` and are never stored
//! in registry maps or formatted in `Debug` output; lookups use SHA-256 digests only.

use std::{
    collections::{HashMap, HashSet},
    fmt, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use collaboration_contracts::{
    BearerRequired, BearerlessSessionCall, McpTokenAuthOutcome, SessionMcpTokenAuthenticator,
    SessionTokenAtCreation, SessionTokenIssuance, SessionTokenIssuanceFuture,
    SessionTokenNotIssued,
};
use collaboration_protocol::{EndpointRef, OperationId, SessionRef};
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;
use zeroize::Zeroizing;

use interactive_session_token_file::TOKEN_PREFIX;
const TOKEN_RANDOM_BYTES: usize = 32;
const HANDLE_RANDOM_BYTES: usize = 16;

/// Opaque handle identifying a `PendingBind` token before a session ID is assigned.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct PendingMcpTokenHandle([u8; HANDLE_RANDOM_BYTES]);

impl fmt::Debug for PendingMcpTokenHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PendingMcpTokenHandle([REDACTED])")
    }
}

/// Newly minted Hop 1 bearer token awaiting session-ID binding.
///
/// Presenting this token before `bind_pending` returns `McpTokenAuthOutcome::AwaitingBind`,
/// which settles as `Authenticated` once it is bound or `Rejected` once it is revoked.
pub struct PendingSessionMcpToken {
    handle: PendingMcpTokenHandle,
    bearer_token: Zeroizing<String>,
    stdio_token_file: Option<PathBuf>,
}

impl PendingSessionMcpToken {
    #[must_use]
    pub fn handle(&self) -> PendingMcpTokenHandle {
        self.handle
    }

    #[must_use]
    pub fn bearer_token(&self) -> &str {
        self.bearer_token.as_str()
    }

    #[must_use]
    pub fn stdio_token_file(&self) -> Option<&Path> {
        self.stdio_token_file.as_deref()
    }

    #[must_use]
    pub fn into_parts(self) -> (PendingMcpTokenHandle, Zeroizing<String>, Option<PathBuf>) {
        (self.handle, self.bearer_token, self.stdio_token_file)
    }
}

impl fmt::Debug for PendingSessionMcpToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PendingSessionMcpToken")
            .field("handle", &self.handle)
            .field("bearer_token", &"[REDACTED]")
            .field("stdio_token_file", &self.stdio_token_file)
            .finish()
    }
}

/// Opaque lease identifying one exact bound Hop 1 bearer credential for a session generation.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct SessionMcpTokenLease([u8; 32]);

impl fmt::Debug for SessionMcpTokenLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SessionMcpTokenLease([REDACTED])")
    }
}

/// Bound Hop 1 bearer token active for one exact `SessionRef`.
pub struct BoundSessionMcpToken {
    session: SessionRef,
    lease: SessionMcpTokenLease,
    bearer_token: Zeroizing<String>,
    stdio_token_file: Option<PathBuf>,
}

impl BoundSessionMcpToken {
    #[must_use]
    pub fn session(&self) -> &SessionRef {
        &self.session
    }

    #[must_use]
    pub fn lease(&self) -> SessionMcpTokenLease {
        self.lease
    }

    #[must_use]
    pub fn bearer_token(&self) -> &str {
        self.bearer_token.as_str()
    }

    #[must_use]
    pub fn stdio_token_file(&self) -> Option<&Path> {
        self.stdio_token_file.as_deref()
    }

    #[must_use]
    pub fn into_parts(self) -> (SessionRef, Zeroizing<String>, Option<PathBuf>) {
        (self.session, self.bearer_token, self.stdio_token_file)
    }

    #[must_use]
    pub fn into_lease_parts(self) -> (SessionMcpTokenLease, Zeroizing<String>, Option<PathBuf>) {
        (self.lease, self.bearer_token, self.stdio_token_file)
    }
}

impl fmt::Debug for BoundSessionMcpToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoundSessionMcpToken")
            .field("session", &self.session)
            .field("bearer_token", &"[REDACTED]")
            .field("stdio_token_file", &self.stdio_token_file)
            .finish()
    }
}

/// RAII guard that revokes a pending Hop 1 token if creation exits without binding it.
pub struct PendingMcpTokenGuard {
    registry: Arc<SessionMcpTokenRegistry>,
    handle: Option<PendingMcpTokenHandle>,
}

impl PendingMcpTokenGuard {
    #[must_use]
    pub fn new(registry: Arc<SessionMcpTokenRegistry>, handle: PendingMcpTokenHandle) -> Self {
        Self {
            registry,
            handle: Some(handle),
        }
    }

    /// Binds the pending token to `session` and disarms drop revocation.
    pub fn bind(mut self, session: SessionRef) -> bool {
        let Some(handle) = self.handle.take() else {
            return false;
        };
        self.registry.bind_pending(&handle, session)
    }

    /// Binds the pending token to `session`, returning its exact lease on success.
    pub fn bind_lease(mut self, session: SessionRef) -> Option<SessionMcpTokenLease> {
        let handle = self.handle.take()?;
        self.registry.bind_pending_lease(&handle, session)
    }

    pub(crate) fn bind_lease_with_token(
        mut self,
        session: SessionRef,
        bearer_token: &str,
    ) -> Option<SessionMcpTokenLease> {
        let lease = self.registry.bind_pending_lease_with_token(
            self.handle.as_ref()?,
            session,
            bearer_token,
        )?;
        self.handle = None;
        Some(lease)
    }
}

impl Drop for PendingMcpTokenGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.registry.revoke_pending(&handle);
        }
    }
}

enum TokenEntry {
    PendingBind {
        _endpoint: EndpointRef,
        _operation_id: OperationId,
        stdio_token_file: Option<PathBuf>,
        /// Tells requests presenting this token how its creation settled. Dropped without a
        /// settlement, it reads as revoked.
        settlement: watch::Sender<PendingSettlement>,
    },
    Bound {
        session: SessionRef,
        stdio_token_file: Option<PathBuf>,
        managed_token_file: Option<PathBuf>,
        holder: TokenHolder,
    },
}

/// Whose token a bound entry is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TokenHolder {
    /// A session the Router launched or loaded, whose MCP client sends the token.
    RouterLaunched,
    /// A chat its owner opened, whose token only the command line reads from its file.
    InteractiveChat,
}

impl TokenEntry {
    fn revoke(self, state: &RegistryState) {
        match self {
            Self::PendingBind {
                stdio_token_file,
                settlement,
                ..
            } => {
                settlement.send_replace(PendingSettlement::Revoked);
                unlink_if_present(stdio_token_file);
            }
            Self::Bound {
                session,
                stdio_token_file,
                managed_token_file,
                ..
            } => {
                unlink_if_present(stdio_token_file);
                if let Some(path) = managed_token_file
                    && !state.by_digest.values().any(|entry| {
                        matches!(entry, Self::Bound { managed_token_file: Some(active), .. } if *active == path)
                    })
                {
                    remove_managed_token_file(&path, &session.session_id);
                }
            }
        }
    }
}

#[derive(Default)]
struct RegistryState {
    by_digest: HashMap<[u8; 32], TokenEntry>,
    pending_by_handle: HashMap<PendingMcpTokenHandle, [u8; 32]>,
    bound_by_session: HashMap<SessionRef, [u8; 32]>,
    /// Admitted interactive sessions: bearerless calls naming them are refused whether or
    /// not a token is bound. Revoking tokens never lifts this.
    bearer_required: HashSet<SessionRef>,
    /// Interactive chats whose admission is complete: MCP calls on this Mac may name them.
    admitted_chats: AdmittedChats,
    /// Bearerless calls in flight, by the session ID each names; an entry is removed when
    /// its count reaches zero.
    bearerless_calls: HashMap<collaboration_protocol::SessionId, usize>,
}

impl RegistryState {
    /// Publishes the new owner of the managed path before revoking the prior entry.
    /// Callers write and revoke deterministic paths under the same lock.
    fn install_bound(
        &mut self,
        digest: [u8; 32],
        session: SessionRef,
        stdio_token_file: Option<PathBuf>,
        managed_token_file: Option<PathBuf>,
        holder: TokenHolder,
    ) {
        let prior = self.bound_by_session.insert(session.clone(), digest);
        self.by_digest.insert(
            digest,
            TokenEntry::Bound {
                session,
                stdio_token_file,
                managed_token_file,
                holder,
            },
        );
        if let Some(prior) = prior {
            self.revoke_digest(&prior);
        }
    }

    fn revoke_digest(&mut self, digest: &[u8; 32]) {
        if let Some(entry) = self.by_digest.remove(digest) {
            entry.revoke(self);
        }
    }
}

/// In-memory SHA-256 registry of active per-session Hop 1 MCP bearer tokens.
pub struct SessionMcpTokenRegistry {
    stdio_token_dir: Option<PathBuf>,
    /// Shared with each held [`collaboration_contracts::BearerlessSessionCall`], which ends
    /// its call in this state when dropped.
    state: Arc<Mutex<RegistryState>>,
    /// Wakes admissions waiting for a session's bearerless calls to end.
    bearerless_call_ended: Arc<tokio::sync::Notify>,
}

impl Default for SessionMcpTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SessionMcpTokenRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_digest
            .len();
        formatter
            .debug_struct("SessionMcpTokenRegistry")
            .field("stdio_token_dir", &self.stdio_token_dir)
            .field("active_entries", &count)
            .finish()
    }
}

impl SessionMcpTokenRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self {
            stdio_token_dir: None,
            state: Arc::default(),
            bearerless_call_ended: Arc::default(),
        }
    }

    /// Creates a registry backed by `stdio_token_dir` (`0700`) and sweeps stale files on boot.
    pub fn with_stdio_token_dir(stdio_token_dir: PathBuf) -> io::Result<Self> {
        Self::sweep_stdio_token_dir(&stdio_token_dir)?;
        Ok(Self {
            stdio_token_dir: Some(stdio_token_dir),
            state: Arc::default(),
            bearerless_call_ended: Arc::default(),
        })
    }

    /// Ensures `dir` exists with `0700` permissions and removes stale ephemeral tokens.
    pub fn sweep_stdio_token_dir(dir: &Path) -> io::Result<()> {
        token_files::sweep_stdio_token_dir(dir)
    }

    #[must_use]
    pub fn stdio_token_dir(&self) -> Option<&Path> {
        self.stdio_token_dir.as_deref()
    }

    /// Mints a `PendingBind` token before `session/new` returns a session ID.
    pub fn mint_pending(
        &self,
        endpoint: EndpointRef,
        operation_id: OperationId,
        stdio_token_dir: Option<&Path>,
    ) -> io::Result<PendingSessionMcpToken> {
        let bearer_token = generate_bearer_token()?;
        let handle = PendingMcpTokenHandle(random_bytes::<HANDLE_RANDOM_BYTES>()?);
        let digest = token_digest(bearer_token.as_str());
        let stdio_token_file = match stdio_token_dir {
            Some(dir) => Some(write_private_token_file(dir, bearer_token.as_str())?),
            None => None,
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.by_digest.insert(
            digest,
            TokenEntry::PendingBind {
                _endpoint: endpoint,
                _operation_id: operation_id,
                stdio_token_file: stdio_token_file.clone(),
                settlement: watch::Sender::new(PendingSettlement::Waiting),
            },
        );
        state.pending_by_handle.insert(handle, digest);
        Ok(PendingSessionMcpToken {
            handle,
            bearer_token,
            stdio_token_file,
        })
    }

    /// Transitions a `PendingBind` token to `Bound { session }`, revoking any prior bound token.
    pub fn bind_pending(&self, handle: &PendingMcpTokenHandle, session: SessionRef) -> bool {
        self.bind_pending_lease(handle, session).is_some()
    }

    /// Transitions a `PendingBind` token to `Bound { session }`, returning its exact lease.
    pub fn bind_pending_lease(
        &self,
        handle: &PendingMcpTokenHandle,
        session: SessionRef,
    ) -> Option<SessionMcpTokenLease> {
        self.bind_pending_credential(handle, session, None)
    }

    /// Binds an exact pending credential and publishes it for managed CLI callers.
    pub fn bind_pending_lease_with_token(
        &self,
        handle: &PendingMcpTokenHandle,
        session: SessionRef,
        bearer_token: &str,
    ) -> Option<SessionMcpTokenLease> {
        self.bind_pending_credential(handle, session, Some(bearer_token))
    }

    fn bind_pending_credential(
        &self,
        handle: &PendingMcpTokenHandle,
        session: SessionRef,
        bearer_token: Option<&str>,
    ) -> Option<SessionMcpTokenLease> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let digest = *state.pending_by_handle.get(handle)?;
        if bearer_token.is_some_and(|token| token_digest(token) != digest) {
            return None;
        }
        let Some(TokenEntry::PendingBind {
            stdio_token_file,
            settlement,
            ..
        }) = state.by_digest.remove(&digest)
        else {
            return None;
        };
        state.pending_by_handle.remove(handle);
        let managed_token_file = bearer_token.and_then(|token| {
            write_managed_token_file(self.stdio_token_dir(), &session.session_id, token)
        });
        state.install_bound(
            digest,
            session.clone(),
            stdio_token_file,
            managed_token_file,
            TokenHolder::RouterLaunched,
        );
        settlement.send_replace(PendingSettlement::Bound(session));
        Some(SessionMcpTokenLease(digest))
    }

    /// Mints a fresh `Bound` token for `session/load` or `session/resume`, revoking any prior token.
    pub fn mint_bound(
        &self,
        session: SessionRef,
        stdio_token_dir: Option<&Path>,
    ) -> io::Result<BoundSessionMcpToken> {
        let bearer_token = generate_bearer_token()?;
        let digest = token_digest(bearer_token.as_str());
        let stdio_token_file = match stdio_token_dir {
            Some(dir) => Some(write_private_token_file(dir, bearer_token.as_str())?),
            None => None,
        };
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let managed_token_file = write_managed_token_file(
                self.stdio_token_dir(),
                &session.session_id,
                bearer_token.as_str(),
            );
            state.install_bound(
                digest,
                session.clone(),
                stdio_token_file.clone(),
                managed_token_file,
                TokenHolder::RouterLaunched,
            );
        }
        Ok(BoundSessionMcpToken {
            session,
            lease: SessionMcpTokenLease(digest),
            bearer_token,
            stdio_token_file,
        })
    }

    /// Revokes a `PendingBind` token and removes its `0600` stdio token file if present.
    pub fn revoke_pending(&self, handle: &PendingMcpTokenHandle) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(digest) = state.pending_by_handle.remove(handle) {
            state.revoke_digest(&digest);
        }
    }

    /// Revokes `session`'s bound token ONLY if its currently active lease matches `lease`.
    ///
    /// A late cleanup from a retired generation can never revoke a successor generation's token.
    pub fn revoke_lease(&self, session: &SessionRef, lease: &SessionMcpTokenLease) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.bound_by_session.get(session) != Some(&lease.0) {
            return false;
        }
        state.bound_by_session.remove(session);
        state.revoke_digest(&lease.0);
        true
    }

    /// Revokes the active `Bound` token for `session` and removes its ephemeral files.
    pub fn revoke_session(&self, session: &SessionRef) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(digest) = state.bound_by_session.remove(session) else {
            return false;
        };
        state.revoke_digest(&digest);
        true
    }

    /// Revokes every pending and bound token, removes all associated `0600` token files and
    /// stops believing any admitted chat: the Host calls this when it stops.
    pub fn revoke_all(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.pending_by_handle.clear();
        state.bound_by_session.clear();
        state.admitted_chats.clear();
        for entry in std::mem::take(&mut state.by_digest).into_values() {
            entry.revoke(&state);
        }
        if let Some(dir) = &self.stdio_token_dir {
            remove_empty_directory(dir);
        }
    }

    /// Restore only a registered managed session. The caller serializes publication
    /// with retirement by holding the registration store during this call.
    pub fn ensure_managed_token_file(&self, session: &SessionRef) -> io::Result<()> {
        if !self.session_requires_bearer_token(&session.session_id) {
            let bound = self.mint_bound(session.clone(), None)?;
            if !self.has_managed_token_file(session) {
                self.revoke_lease(session, &bound.lease());
                return Err(io::Error::other("managed bearer file unavailable"));
            }
        }
        Ok(())
    }

    /// The file with the credential of a session that the Router launched. `None` for a chat that
    /// its owner opened and for a session without a credential.
    pub fn router_session_token_file(&self, session: &SessionRef) -> io::Result<Option<PathBuf>> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match state
            .bound_by_session
            .get(session)
            .and_then(|digest| state.by_digest.get(digest))
        {
            Some(TokenEntry::Bound {
                managed_token_file,
                holder: TokenHolder::RouterLaunched,
                ..
            }) => managed_token_file
                .clone()
                .map(Some)
                .ok_or_else(|| io::Error::other("managed bearer file unavailable")),
            _ => Ok(None),
        }
    }

    #[must_use]
    pub fn has_managed_token_file(&self, session: &SessionRef) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(
            state
                .bound_by_session
                .get(session)
                .and_then(|digest| state.by_digest.get(digest)),
            Some(TokenEntry::Bound {
                managed_token_file: Some(_),
                ..
            })
        )
    }

    #[must_use]
    pub fn has_bound_token(&self, session: &SessionRef) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bound_by_session
            .contains_key(session)
    }
}

impl Drop for SessionMcpTokenRegistry {
    fn drop(&mut self) {
        self.revoke_all();
    }
}

impl SessionMcpTokenAuthenticator for SessionMcpTokenRegistry {
    fn authenticate(&self, bearer_token: &str) -> McpTokenAuthOutcome {
        if !bearer_token.starts_with(TOKEN_PREFIX) {
            return McpTokenAuthOutcome::Rejected;
        }
        let digest = token_digest(bearer_token);
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        match state.by_digest.get(&digest) {
            Some(TokenEntry::Bound { session, .. }) => {
                McpTokenAuthOutcome::Authenticated(session.clone())
            }
            // Subscribed under the lock that binds and revokes, so a settlement racing this
            // check is never missed.
            Some(TokenEntry::PendingBind { settlement, .. }) => {
                McpTokenAuthOutcome::AwaitingBind(bind_wait(settlement.subscribe()))
            }
            None => McpTokenAuthOutcome::Rejected,
        }
    }

    fn session_requires_bearer_token(
        &self,
        session_id: &collaboration_protocol::SessionId,
    ) -> bool {
        requires_bearer(
            &self.state.lock().unwrap_or_else(PoisonError::into_inner),
            session_id,
        )
    }

    fn begin_bearerless_call(
        &self,
        session_id: &collaboration_protocol::SessionId,
    ) -> Result<BearerlessSessionCall, BearerRequired> {
        self.begin_bearerless_session_call(session_id)
    }

    fn admitted_interactive_session(
        &self,
        session_id: &collaboration_protocol::SessionId,
    ) -> Option<SessionRef> {
        admitted_chat(
            &self.state.lock().unwrap_or_else(PoisonError::into_inner),
            session_id,
        )
    }

    fn is_router_launched(&self, session_id: &collaboration_protocol::SessionId) -> bool {
        is_router_launched(
            &self.state.lock().unwrap_or_else(PoisonError::into_inner),
            session_id,
        )
    }
}

impl SessionTokenAtCreation for SessionMcpTokenRegistry {
    fn request<'session>(
        &'session self,
        session: &'session SessionRef,
    ) -> SessionTokenIssuanceFuture<'session> {
        // Never mint a surprise fallback credential if the pending token failed to bind
        // or was already revoked during close/shutdown.
        let outcome = if self.has_bound_token(session) {
            SessionTokenIssuance::Issued
        } else {
            SessionTokenIssuance::NotIssued(SessionTokenNotIssued::Unavailable)
        };
        Box::pin(std::future::ready(outcome))
    }
}

fn generate_bearer_token() -> io::Result<Zeroizing<String>> {
    let raw = Zeroizing::new(random_bytes::<TOKEN_RANDOM_BYTES>()?);
    let mut token = Zeroizing::new(String::with_capacity(
        TOKEN_PREFIX.len() + TOKEN_RANDOM_BYTES * 2,
    ));
    token.push_str(TOKEN_PREFIX);
    encode_lowercase_hex(raw.as_slice(), &mut token);
    Ok(token)
}

fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes)
}

fn encode_lowercase_hex(bytes: &[u8], out: &mut String) {
    use std::fmt::Write as _;
    for &byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
}

fn token_digest(bearer_token: &str) -> [u8; 32] {
    let digest = Sha256::digest(bearer_token.as_bytes());
    let mut out = [0_u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

#[path = "session_mcp_pending_settlement.rs"]
mod pending_settlement;
use pending_settlement::{PendingSettlement, bind_wait};

#[path = "session_mcp_token_files.rs"]
mod token_files;
use token_files::{
    remove_empty_directory, remove_managed_token_file, unlink_if_present, write_managed_token_file,
    write_private_token_file,
};

#[path = "session_mcp_persistent_tokens.rs"]
mod persistent_tokens;
use persistent_tokens::requires_bearer;
pub use persistent_tokens::{PersistentTokenError, PersistentTokenIssue};

#[path = "session_mcp_admitted_chats.rs"]
mod admitted_chats;
use admitted_chats::{AdmittedChats, admitted_chat, is_router_launched};

#[cfg(test)]
#[path = "session_mcp_tokens_test.rs"]
mod tests;
