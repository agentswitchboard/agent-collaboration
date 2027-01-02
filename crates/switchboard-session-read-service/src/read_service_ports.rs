//! What the read service asks of the rest of the Router. The Host implements these over its
//! session registrations and approval custody; the read service owns neither.

use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::watch;

use switchboard_session_log::SessionLogKey;
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::{ApprovalRequestId, AttachmentGeneration, SessionId};

/// One session this Router holds: where its log is, the attachment generation it is on now,
/// and whether an agent program runs it in this Router run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionDirectoryEntry {
    pub log_key: SessionLogKey,
    pub attachment_generation: AttachmentGeneration,
    pub running: bool,
    pub workspace_id: Option<workspace_ids::WorkspaceId>,
}

impl SessionDirectoryEntry {
    pub fn same_binding(&self, other: &Self) -> bool {
        self.log_key == other.log_key
            && self.workspace_id == other.workspace_id
            && self.attachment_generation == other.attachment_generation
    }
    /// The entry for a hub session: its log is keyed by the endpoint that holds it and the
    /// agent's session id, in the session log's one key form.
    #[must_use]
    pub fn for_hub_session(
        service_id: &str,
        endpoint_id: &str,
        session_id: &str,
        attachment_generation: AttachmentGeneration,
        running: bool,
    ) -> Self {
        Self {
            log_key: SessionLogKey::for_hub_session(service_id, endpoint_id, session_id),
            attachment_generation,
            running,
            workspace_id: None,
        }
    }
}

/// A directory lookup: it reads the Router's durable stores, never a copy kept on the side.
pub type DirectoryLookup<'call, Found> =
    Pin<Box<dyn Future<Output = Option<Found>> + Send + 'call>>;

/// Keeps the two stores stable through the synchronous release callback.
pub type BindingLease<'a> = Box<dyn Send + 'a>;

type BindingWrites = tokio::sync::broadcast::Receiver<Option<SessionId>>;

pub enum BindingChange {
    FullRebuild,
    Sessions(Vec<SessionId>),
}

pub struct BindingChanges {
    pub sessions: watch::Receiver<u64>,
    pub credentials: watch::Receiver<u64>,
    pub read_scope: watch::Receiver<u64>,
    session_row_writes: Arc<AtomicU64>,
    seen_writes: u64,
    writes: Option<(BindingWrites, BindingWrites)>,
    scope_changed: bool,
}

impl BindingChanges {
    /// Subscribe under the session store lock before the first lookup.
    #[must_use]
    pub fn new(
        sessions: watch::Receiver<u64>,
        credentials: watch::Receiver<u64>,
        read_scope: watch::Receiver<u64>,
        session_row_writes: Arc<AtomicU64>,
    ) -> Self {
        let seen_writes = session_row_writes.load(Ordering::Relaxed);
        Self {
            sessions,
            credentials,
            read_scope,
            session_row_writes,
            seen_writes,
            writes: None,
            scope_changed: false,
        }
    }

    #[must_use]
    pub fn with_binding_writes(
        mut self,
        sessions: BindingWrites,
        credentials: BindingWrites,
    ) -> Self {
        self.writes = Some((sessions, credentials));
        self
    }

    /// Called with both writer locks held after a wake. Consume the entire
    /// committed prefix, including commits coalesced by either watch.
    pub fn take_change(&mut self) -> BindingChange {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut rebuild = std::mem::take(&mut self.scope_changed)
            || self.read_scope.has_changed().unwrap_or(true);
        // Scope changes can arrive independently of the store locks. Leave
        // any new scope notification pending for the next wake.
        self.sessions.borrow_and_update();
        self.credentials.borrow_and_update();
        self.seen_writes = self.session_row_writes.load(Ordering::Relaxed);
        let Some((sessions, credentials)) = &mut self.writes else {
            return BindingChange::FullRebuild;
        };
        let mut ids = std::collections::BTreeSet::new();
        for source in [sessions, credentials] {
            loop {
                match source.try_recv() {
                    Ok(Some(id)) => {
                        ids.insert(id);
                    }
                    Ok(None) | Err(TryRecvError::Lagged(_)) => rebuild = true,
                    Err(TryRecvError::Closed | TryRecvError::Empty) => break,
                }
            }
        }
        if rebuild || ids.is_empty() {
            BindingChange::FullRebuild
        } else {
            BindingChange::Sessions(ids.into_iter().collect())
        }
    }

    /// Sample before the caller reads. We can already see the next writer's
    /// count, so every subsequent lookup must take the same store lock and
    /// wait for that writer to finish.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        loop {
            let check_writes = tokio::select! {
                result = self.sessions.changed() => { result?; true }
                result = self.credentials.changed() => { result?; false }
                result = self.read_scope.changed() => { result?; self.scope_changed = true; false }
            };
            let writes = self.session_row_writes.load(Ordering::Relaxed);
            if !check_writes || writes != self.seen_writes {
                self.seen_writes = writes;
                return Ok(());
            }
        }
    }
}

/// The Router's own map from a session's read address to its log. Looking a session up never
/// loads or starts it.
pub trait ReadSessionDirectory: Send + Sync {
    /// None refuses access. A private session requires the owner's lease in
    /// addition to normal workspace authorization. A live stream retains the guard.
    fn side_access<'a>(
        &'a self,
        _entry: &'a SessionDirectoryEntry,
        _person: &'a workspace_ids::PersonId,
        _lease: Option<&'a workspace_ids::SideLeaseId>,
        _clock: Arc<dyn router_clock::RuntimeClock>,
        _follow: bool,
    ) -> DirectoryLookup<'a, (bool, Box<dyn Send + Sync>)> {
        Box::pin(async { Some((false, Box::new(()) as Box<dyn Send + Sync>)) })
    }

    fn archived<'a>(&'a self, id: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry>;
    fn history<'a>(&'a self, id: &'a SessionId) -> DirectoryLookup<'a, SessionDirectoryEntry> {
        Box::pin(async move {
            match self.locate(id).await {
                Some(live) => Some(live),
                None => self.archived(id).await,
            }
        })
    }
    /// The session with this provider session id on this Router, if it has one.
    fn locate<'call>(
        &'call self,
        session_id: &'call SessionId,
    ) -> DirectoryLookup<'call, SessionDirectoryEntry>;

    fn hold_entry<'a>(
        &'a self,
        id: &'a SessionId,
        expected: &'a SessionDirectoryEntry,
    ) -> DirectoryLookup<'a, BindingLease<'a>> {
        Box::pin(async move {
            let actual = self.locate(id).await?;
            actual
                .same_binding(expected)
                .then(|| Box::new(()) as BindingLease<'a>)
        })
    }

    fn binding_changes(&self) -> DirectoryLookup<'_, BindingChanges> {
        Box::pin(async { None })
    }

    fn search_address<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
        _person: &'call workspace_ids::PersonId,
        _lease: Option<&'call workspace_ids::SideLeaseId>,
        _clock: Arc<dyn router_clock::RuntimeClock>,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)> {
        self.address_of(log_key)
    }

    /// The provider session id and current attachment generation of the session whose log is
    /// `log_key`, for addressing a search hit.
    fn address_of<'call>(
        &'call self,
        log_key: &'call SessionLogKey,
    ) -> DirectoryLookup<'call, (SessionId, AttachmentGeneration)>;
}

/// Which approval a logged wait was for, told only to a destination of that approval. The log
/// keeps only the Router's private reference (R49); custody knows the request and who may
/// answer it.
pub trait ApprovalWaitDisclosure: Send + Sync {
    /// The approval `private_ref` names, when `principal` is one of its destinations.
    fn destination_request(
        &self,
        principal: &VerifiedReadPrincipal,
        private_ref: &str,
    ) -> Option<ApprovalRequestId>;
}

/// A queue-wide wait, applicable only to runnable entries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PassingWait {
    pub reason: switchboard_session_payloads::WaitingReason,
}

/// The owner supplies a snapshot and subsequent changes without acquiring its command lock.
pub trait WaitingReasonPort: Send + Sync {
    fn subscribe(&self, key: &SessionLogKey) -> watch::Receiver<Option<PassingWait>>;
}
