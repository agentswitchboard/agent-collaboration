//! Per-session Hop 1 MCP bearer token registry and stdio token-file custody.
//!
//! Plaintext tokens are 256-bit CSPRNG values prefixed with `sb_mcp_` and are never stored
//! in registry maps or formatted in `Debug` output; lookups use SHA-256 digests only.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write as _},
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
/// Presenting this token before `bind_pending` always returns `McpTokenAuthOutcome::Rejected`.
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
    },
    Bound {
        session: SessionRef,
        stdio_token_file: Option<PathBuf>,
    },
}

impl TokenEntry {
    fn into_stdio_token_file(self) -> Option<PathBuf> {
        match self {
            Self::PendingBind {
                stdio_token_file, ..
            }
            | Self::Bound {
                stdio_token_file, ..
            } => stdio_token_file,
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
    /// Bearerless calls in flight, by the session ID each names; an entry is removed when
    /// its count reaches zero.
    bearerless_calls: HashMap<collaboration_protocol::SessionId, usize>,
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

    /// Ensures `dir` exists with `0700` permissions and removes leftover stdio token files.
    ///
    /// Only the registry's own `mcp-<hex>.token` files are removed: an admitted interactive
    /// session's persistent token file never is, even when both live in one directory.
    pub fn sweep_stdio_token_dir(dir: &Path) -> io::Result<()> {
        ensure_private_directory(dir)?;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if entry.file_type()?.is_file() && is_stdio_token_file_name(&entry.file_name()) {
                let _removed = fs::remove_file(entry.path());
            }
        }
        Ok(())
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
        let (lease, removed_file) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let digest = state.pending_by_handle.remove(handle)?;
            let Some(TokenEntry::PendingBind {
                stdio_token_file, ..
            }) = state.by_digest.remove(&digest)
            else {
                return None;
            };
            let prior_file = state
                .bound_by_session
                .insert(session.clone(), digest)
                .and_then(|old_digest| state.by_digest.remove(&old_digest))
                .and_then(TokenEntry::into_stdio_token_file);
            state.by_digest.insert(
                digest,
                TokenEntry::Bound {
                    session,
                    stdio_token_file,
                },
            );
            (SessionMcpTokenLease(digest), prior_file)
        };
        unlink_if_present(removed_file);
        Some(lease)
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
        let prior_file = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let prior = state
                .bound_by_session
                .insert(session.clone(), digest)
                .and_then(|old_digest| state.by_digest.remove(&old_digest))
                .and_then(TokenEntry::into_stdio_token_file);
            state.by_digest.insert(
                digest,
                TokenEntry::Bound {
                    session: session.clone(),
                    stdio_token_file: stdio_token_file.clone(),
                },
            );
            prior
        };
        unlink_if_present(prior_file);
        Ok(BoundSessionMcpToken {
            session,
            lease: SessionMcpTokenLease(digest),
            bearer_token,
            stdio_token_file,
        })
    }

    /// Revokes a `PendingBind` token and removes its `0600` stdio token file if present.
    pub fn revoke_pending(&self, handle: &PendingMcpTokenHandle) {
        let file = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .pending_by_handle
                .remove(handle)
                .and_then(|digest| state.by_digest.remove(&digest))
                .and_then(TokenEntry::into_stdio_token_file)
        };
        unlink_if_present(file);
    }

    /// Revokes `session`'s bound token ONLY if its currently active lease matches `lease`.
    ///
    /// A late cleanup from a retired generation can never revoke a successor generation's token.
    pub fn revoke_lease(&self, session: &SessionRef, lease: &SessionMcpTokenLease) -> bool {
        let (revoked, file) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.bound_by_session.get(session) != Some(&lease.0) {
                return false;
            }
            state.bound_by_session.remove(session);
            let file = state
                .by_digest
                .remove(&lease.0)
                .and_then(TokenEntry::into_stdio_token_file);
            (true, file)
        };
        unlink_if_present(file);
        revoked
    }

    /// Revokes the active `Bound` token for `session` and removes its `0600` file if present.
    pub fn revoke_session(&self, session: &SessionRef) {
        let file = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .bound_by_session
                .remove(session)
                .and_then(|digest| state.by_digest.remove(&digest))
                .and_then(TokenEntry::into_stdio_token_file)
        };
        unlink_if_present(file);
    }

    /// Revokes every pending and bound token and removes all associated `0600` token files.
    pub fn revoke_all(&self) {
        let files: Vec<PathBuf> = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.pending_by_handle.clear();
            state.bound_by_session.clear();
            state
                .by_digest
                .drain()
                .filter_map(|(_, entry)| entry.into_stdio_token_file())
                .collect()
        };
        for file in files {
            let _removed = fs::remove_file(file);
        }
        if let Some(dir) = &self.stdio_token_dir {
            let _removed = fs::remove_dir(dir);
        }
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
            Some(TokenEntry::PendingBind { .. }) | None => McpTokenAuthOutcome::Rejected,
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

fn ensure_private_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // Never set a mode through a symlink: the directory itself must be real.
        if !fs::symlink_metadata(dir)?.file_type().is_dir() {
            return Err(io::Error::other(
                "the token directory must be a real directory, not a symlink",
            ));
        }
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

fn write_private_token_file(dir: &Path, bearer_token: &str) -> io::Result<PathBuf> {
    ensure_private_directory(dir)?;
    let name_bytes = random_bytes::<16>()?;
    let mut file_name = String::with_capacity("mcp-".len() + 32 + ".token".len());
    file_name.push_str("mcp-");
    encode_lowercase_hex(&name_bytes, &mut file_name);
    file_name.push_str(".token");
    let path = dir.join(file_name);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    if let Err(error) = file
        .write_all(bearer_token.as_bytes())
        .and_then(|()| file.flush())
    {
        drop(file);
        let _removed = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

/// `mcp-<32 lowercase hex>.token`, the only name [`write_private_token_file`] writes.
fn is_stdio_token_file_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix("mcp-"))
        .and_then(|rest| rest.strip_suffix(".token"))
        .is_some_and(|hex| {
            hex.len() == 32
                && hex
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn unlink_if_present(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _removed = fs::remove_file(path);
    }
}

#[path = "session_mcp_persistent_tokens.rs"]
mod persistent_tokens;
use persistent_tokens::requires_bearer;
pub use persistent_tokens::{PersistentTokenError, PersistentTokenIssue};

#[cfg(test)]
#[path = "session_mcp_tokens_test.rs"]
mod tests;
