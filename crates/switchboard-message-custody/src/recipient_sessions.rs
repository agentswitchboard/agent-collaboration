use router_clock::{ClockInstant, RuntimeClock};
use std::{
    future::{Future, poll_fn},
    pin::Pin,
    sync::Arc,
    task::Poll,
    time::Duration,
};
pub use workspace_ids::SessionId;

/// Stay below the collaboration client's 30-second DEFAULT_CALL_TIMEOUT so a
/// slow inventory can return CouldNotTell before the client drops the call.
pub const RECIPIENT_LOOKUP_BUDGET: Duration = Duration::from_secs(10);

/// The session directory's answer about one addressed session on this Mac.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecipientSessionAnswer {
    KnownOnce,
    SessionClosed,
    UnknownSession,
    AmbiguousSession,
    CouldNotTell,
}

/// The receiving Mac checks the saved session before delivery and again before a wake.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeliveryKind {
    Message,
    Wake,
}

/// Only a saved decision can override the session's live or on-disk sightings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedDelivery {
    Unrestricted,
    Closed,
    Unavailable,
}

pub type SavedDeliveryRead<'a> = Pin<Box<dyn Future<Output = SavedDelivery> + Send + 'a>>;

/// The Host supplies this lookup so custody can check a local recipient before it makes an inbox decision.
pub trait RecipientSessionDirectory: Send + Sync {
    fn saved_delivery<'a>(
        &'a self,
        _id: &'a SessionId,
        _kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(std::future::ready(SavedDelivery::Unrestricted))
    }

    /// Check whether exactly one provider knows this session, including when it is idle.
    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>>;

    /// Check using the offer's deadline. A composite lookup keeps the evidence
    /// supplied by any authority that answered before the budget ran out.
    fn query_until<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        clock: &'lookup dyn RuntimeClock,
        deadline: ClockInstant,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = clock.sleep_until(deadline) => RecipientSessionAnswer::CouldNotTell,
                answer = self.query_recipient_session(session_id) => answer,
            }
        })
    }

    /// Check with an early `known_deadline` and a final `deadline` in one lookup.
    ///
    /// Once `known_deadline` passes, if one match is already proved (`KnownOnce`) with
    /// unrestricted saved delivery, the lookup ends without waiting for slow lists.
    /// While nothing is found yet, the lookup continues until `deadline`.
    fn query_until_or_known<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        clock: &'lookup dyn RuntimeClock,
        known_deadline: ClockInstant,
        deadline: ClockInstant,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        let _ = known_deadline;
        self.query_until(session_id, clock, deadline)
    }
}

/// What one authority established about the addressed session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionInventoryAnswer {
    Complete(usize),
    /// The authority may be hiding more matches.
    AtLeast(usize),
}

impl SessionInventoryAnswer {
    const fn proved(self) -> usize {
        match self {
            Self::Complete(count) | Self::AtLeast(count) => count,
        }
    }

    #[must_use]
    pub const fn merge(self, other: Self) -> Self {
        let proved = self.proved().saturating_add(other.proved());
        match (self, other) {
            (Self::AtLeast(_), _) | (_, Self::AtLeast(_)) => Self::AtLeast(proved),
            _ => Self::Complete(proved),
        }
    }
}

const EMPTY_INVENTORY: SessionInventoryAnswer = SessionInventoryAnswer::Complete(0);
const UNAVAILABLE_INVENTORY: SessionInventoryAnswer = SessionInventoryAnswer::AtLeast(0);

pub type InventoryRead<'lookup> =
    Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>>;

/// Which role this lookup plays in resolving the addressed session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionInventorySource {
    Independent,
    ManagedCodex,
    CodexCatalog,
    ManagedClaude,
    ClaudeTerminal,
    ManagedAntigravity,
    AntigravityCli,
    /// A chat admitted with `codex-router session admit`, known from its stored credential.
    AdmittedInteractive,
}

/// A disjoint part of an authority. Its completed answer replaces any evidence
/// the authority could already prove before starting the read.
pub struct SessionInventoryPart<'lookup> {
    pub source: SessionInventorySource,
    pub observed: SessionInventoryAnswer,
    pub read: InventoryRead<'lookup>,
    /// Invoked by [`CombinedRecipientSessionDirectory`] only when the lookup ends
    /// because its time ran out while this part was still pending (never on
    /// `SessionClosed`, early `AmbiguousSession`, or a dropped caller).
    pub on_timeout: Option<Box<dyn FnOnce() + Send + 'lookup>>,
}

/// One source of session existence evidence on this Mac.
pub trait SessionInventory: Send + Sync {
    fn saved_delivery<'a>(
        &'a self,
        _id: &'a SessionId,
        _kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(std::future::ready(SavedDelivery::Unrestricted))
    }

    fn lookup_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> InventoryRead<'lookup>;

    /// The deadline, when supplied by custody, uses the Host's injected clock.
    fn lookup_parts<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        _deadline: Option<ClockInstant>,
    ) -> Vec<SessionInventoryPart<'lookup>> {
        vec![SessionInventoryPart {
            source: SessionInventorySource::Independent,
            observed: UNAVAILABLE_INVENTORY,
            read: self.lookup_session(session_id),
            on_timeout: None,
        }]
    }
}

/// An authority that has yet to become readable during startup.
pub struct UnavailableSessionInventory;

impl SessionInventory for UnavailableSessionInventory {
    fn lookup_session<'lookup>(
        &'lookup self,
        _: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = SessionInventoryAnswer> + Send + 'lookup>> {
        Box::pin(std::future::ready(UNAVAILABLE_INVENTORY))
    }
}

/// Combine inventory evidence into one directory answer:
/// - two or more truly distinct matches -> `AmbiguousSession`
/// - one proved match (even if another authority could not be read) -> `KnownOnce`
/// - zero proved matches with an incomplete authority -> `CouldNotTell`
/// - zero proved matches with all authorities complete -> `UnknownSession`
pub fn combine_inventory_answers(
    answers: impl IntoIterator<Item = SessionInventoryAnswer>,
) -> RecipientSessionAnswer {
    recipient_answer(
        answers
            .into_iter()
            .fold(EMPTY_INVENTORY, SessionInventoryAnswer::merge),
    )
}

const fn recipient_answer(summary: SessionInventoryAnswer) -> RecipientSessionAnswer {
    match summary {
        SessionInventoryAnswer::Complete(2..) | SessionInventoryAnswer::AtLeast(2..) => {
            RecipientSessionAnswer::AmbiguousSession
        }
        SessionInventoryAnswer::Complete(1) | SessionInventoryAnswer::AtLeast(1) => {
            RecipientSessionAnswer::KnownOnce
        }
        SessionInventoryAnswer::AtLeast(0) => RecipientSessionAnswer::CouldNotTell,
        SessionInventoryAnswer::Complete(0) => RecipientSessionAnswer::UnknownSession,
    }
}

/// Combined sighting evidence across sources before converting to [`RecipientSessionAnswer`].
/// Preserves the difference between a clear single match and an unresolved managed/local
/// duplicate (`AtLeast(0)` managed beside two or more local sightings).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CombinedEvidence {
    Clear(SessionInventoryAnswer),
    UnresolvedDuplicate { proved: usize },
}

impl CombinedEvidence {
    const EMPTY: Self = Self::Clear(EMPTY_INVENTORY);

    const fn proved(self) -> usize {
        match self {
            Self::Clear(answer) => answer.proved(),
            Self::UnresolvedDuplicate { proved } => proved,
        }
    }

    const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Clear(left), Self::Clear(right)) => Self::Clear(left.merge(right)),
            (left, right) => Self::UnresolvedDuplicate {
                proved: left.proved().saturating_add(right.proved()),
            },
        }
    }

    const fn into_answer(self) -> RecipientSessionAnswer {
        match self {
            Self::Clear(summary) => recipient_answer(summary),
            Self::UnresolvedDuplicate { proved: 2.. } => RecipientSessionAnswer::AmbiguousSession,
            Self::UnresolvedDuplicate { proved: 0..=1 } => RecipientSessionAnswer::CouldNotTell,
        }
    }
}

fn resolve_recipient_parts(
    parts: impl IntoIterator<Item = (SessionInventorySource, SessionInventoryAnswer)>,
) -> RecipientSessionAnswer {
    let mut independent = EMPTY_INVENTORY;
    let mut managed_codex = EMPTY_INVENTORY;
    let mut codex_catalog = EMPTY_INVENTORY;
    let mut managed_claude = EMPTY_INVENTORY;
    let mut claude_terminal = EMPTY_INVENTORY;
    let mut managed_antigravity = EMPTY_INVENTORY;
    let mut antigravity_cli = EMPTY_INVENTORY;
    let mut admitted_interactive = EMPTY_INVENTORY;
    for (source, answer) in parts {
        let slot = match source {
            SessionInventorySource::Independent => &mut independent,
            SessionInventorySource::ManagedCodex => &mut managed_codex,
            SessionInventorySource::CodexCatalog => &mut codex_catalog,
            SessionInventorySource::ManagedClaude => &mut managed_claude,
            SessionInventorySource::ClaudeTerminal => &mut claude_terminal,
            SessionInventorySource::ManagedAntigravity => &mut managed_antigravity,
            SessionInventorySource::AntigravityCli => &mut antigravity_cli,
            SessionInventorySource::AdmittedInteractive => &mut admitted_interactive,
        };
        *slot = slot.merge(answer);
    }
    let sighted = [
        CombinedEvidence::Clear(independent),
        prefer_managed_over_local(managed_codex, codex_catalog),
        prefer_managed_over_local(managed_claude, claude_terminal),
        prefer_managed_over_local(managed_antigravity, antigravity_cli),
    ]
    .into_iter()
    .fold(CombinedEvidence::EMPTY, CombinedEvidence::merge);
    count_admitted_once(sighted, admitted_interactive).into_answer()
}

/// An admitted interactive credential names exactly one chat on this Mac: every other
/// sighting of the same ID (the Codex thread store, a Claude terminal, an Antigravity
/// conversation file, a managed provider row) is that same chat. So the credential counts
/// once and fills the gap the sightings leave, without ever making an admitted chat look
/// ambiguous or unknown. An unreadable credential store proves nothing either way.
fn count_admitted_once(
    sighted: CombinedEvidence,
    admitted: SessionInventoryAnswer,
) -> CombinedEvidence {
    if admitted.proved() == 0 {
        return sighted.merge(CombinedEvidence::Clear(admitted));
    }
    if sighted.proved() >= 2 {
        sighted
    } else {
        CombinedEvidence::Clear(SessionInventoryAnswer::Complete(1))
    }
}

/// A managed provider claim owns this Mac's address when the same session ID is
/// also observed through that provider's local CLI or terminal files (Claude
/// Code terminal sessions, or Antigravity CLI conversation databases).
///
/// For Claude, a terminal sighting of the same ID has no separate address even
/// when someone reuses the ID in another project (Claude Code 2.1.331) or opens
/// the pre-clear conversation after a context reset kept the ACP ID but minted
/// a new native ID (claude-agent-acp 0.117.0). For Antigravity, an ACP-managed
/// `agy` session also writes its `<uuid>.db` file under
/// `~/.gemini/antigravity-cli/conversations/`, so both sightings belong to the
/// same session and must count once.
///
/// When the managed list cannot prove absence (`AtLeast(0)`) while local files
/// show two or more matches, evidence for two exists that only the managed list
/// can resolve, so this returns [`CombinedEvidence::UnresolvedDuplicate`] rather
/// than collapsing to a clear single match.
fn prefer_managed_over_local(
    managed: SessionInventoryAnswer,
    local: SessionInventoryAnswer,
) -> CombinedEvidence {
    match managed {
        SessionInventoryAnswer::Complete(0) => CombinedEvidence::Clear(local),
        SessionInventoryAnswer::AtLeast(0) if local.proved() >= 2 => {
            CombinedEvidence::UnresolvedDuplicate { proved: 1 }
        }
        SessionInventoryAnswer::AtLeast(0) => {
            let local_count = local.proved().min(1);
            let local = match local {
                SessionInventoryAnswer::Complete(_) => {
                    SessionInventoryAnswer::Complete(local_count)
                }
                SessionInventoryAnswer::AtLeast(_) => SessionInventoryAnswer::AtLeast(local_count),
            };
            CombinedEvidence::Clear(managed.merge(local))
        }
        SessionInventoryAnswer::Complete(_) | SessionInventoryAnswer::AtLeast(_) => {
            let local = match local {
                SessionInventoryAnswer::Complete(_) => SessionInventoryAnswer::Complete(0),
                SessionInventoryAnswer::AtLeast(_) => SessionInventoryAnswer::AtLeast(0),
            };
            CombinedEvidence::Clear(managed.merge(local))
        }
    }
}

/// Resolves endpoint-free addresses against the Mac's session sources.
pub struct CombinedRecipientSessionDirectory {
    sources: RecipientSessionSources,
    admitted_interactive: Option<Arc<dyn SessionInventory>>,
}

/// All of the authorities that can hold a recipient on this Mac.
pub struct RecipientSessionSources {
    pub codex: Arc<dyn SessionInventory>,
    pub managed_providers: Arc<dyn SessionInventory>,
    pub claude_terminal: Arc<dyn SessionInventory>,
    pub antigravity_cli: Arc<dyn SessionInventory>,
}

impl CombinedRecipientSessionDirectory {
    #[must_use]
    pub fn new(sources: RecipientSessionSources) -> Self {
        Self {
            sources,
            admitted_interactive: None,
        }
    }

    /// Also counts chats admitted with `codex-router session admit`; see
    /// [`SessionInventorySource::AdmittedInteractive`].
    #[must_use]
    pub fn with_admitted_interactive_sessions(
        mut self,
        admitted: Arc<dyn SessionInventory>,
    ) -> Self {
        self.admitted_interactive = Some(admitted);
        self
    }

    async fn query<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        cutoff: Option<ClockInstant>,
        mut known_deadline: Option<Pin<Box<dyn Future<Output = ()> + Send + 'lookup>>>,
        deadline: impl Future<Output = ()> + Send + 'lookup,
    ) -> RecipientSessionAnswer {
        let mut parts: Vec<PendingPart<'lookup>> = self
            .sources
            .codex
            .lookup_parts(session_id, cutoff)
            .into_iter()
            .map(|part| SessionInventoryPart {
                source: SessionInventorySource::CodexCatalog,
                ..part
            })
            .chain(
                [
                    &self.sources.managed_providers,
                    &self.sources.claude_terminal,
                    &self.sources.antigravity_cli,
                ]
                .into_iter()
                .flat_map(|source| source.lookup_parts(session_id, cutoff)),
            )
            .chain(self.admitted_interactive.iter().flat_map(|admitted| {
                admitted
                    .lookup_parts(session_id, cutoff)
                    .into_iter()
                    .map(|part| SessionInventoryPart {
                        source: SessionInventorySource::AdmittedInteractive,
                        ..part
                    })
            }))
            .map(|part| PendingPart {
                source: part.source,
                answer: part.observed,
                read: Some(part.read),
                on_timeout: part.on_timeout,
            })
            .collect();
        let mut summary =
            resolve_recipient_parts(parts.iter().map(|part| (part.source, part.answer)));
        let mut saved = self.saved_delivery(session_id, DeliveryKind::Message);
        // A live owner can already establish a collision even while its store is
        // held. Disk-only collisions must wait for the authoritative saved answer.
        let live_claim = parts.iter().any(|part| part.answer.proved() > 0);
        let mut delivery = None;
        let mut past_known_deadline = false;
        let mut deadline = std::pin::pin!(deadline);
        poll_fn(|context| {
            if delivery.is_none()
                && let Poll::Ready(result) = saved.as_mut().poll(context)
            {
                if result == SavedDelivery::Closed {
                    return Poll::Ready(RecipientSessionAnswer::SessionClosed);
                }
                delivery = Some(result);
            }
            // Native discovery can unblock the saved store. Gate the decision
            // on the saved answer while independent reads continue to run.
            for part in &mut parts {
                if let Some(read) = &mut part.read
                    && let Poll::Ready(completed) = read.as_mut().poll(context)
                {
                    part.answer = completed;
                    part.read = None;
                }
            }
            summary = resolve_recipient_parts(parts.iter().map(|part| (part.source, part.answer)));
            if summary == RecipientSessionAnswer::AmbiguousSession
                && (live_claim || delivery.is_some())
            {
                return Poll::Ready(summary);
            }
            if delivery.is_some() && parts.iter().all(|part| part.read.is_none()) {
                return Poll::Ready(if delivery == Some(SavedDelivery::Unrestricted) {
                    summary
                } else {
                    RecipientSessionAnswer::CouldNotTell
                });
            }
            if !past_known_deadline
                && let Some(early) = known_deadline.as_mut()
                && early.as_mut().poll(context).is_ready()
            {
                past_known_deadline = true;
                known_deadline = None;
            }
            if past_known_deadline
                && delivery == Some(SavedDelivery::Unrestricted)
                && summary == RecipientSessionAnswer::KnownOnce
            {
                notify_pending_timeouts(&mut parts);
                return Poll::Ready(RecipientSessionAnswer::KnownOnce);
            }
            if deadline.as_mut().poll(context).is_ready() {
                notify_pending_timeouts(&mut parts);
                return Poll::Ready(if delivery == Some(SavedDelivery::Unrestricted) {
                    summary
                } else {
                    RecipientSessionAnswer::CouldNotTell
                });
            }
            Poll::Pending
        })
        .await
    }
}

struct PendingPart<'lookup> {
    source: SessionInventorySource,
    answer: SessionInventoryAnswer,
    read: Option<InventoryRead<'lookup>>,
    on_timeout: Option<Box<dyn FnOnce() + Send + 'lookup>>,
}

fn notify_pending_timeouts(parts: &mut [PendingPart<'_>]) {
    for part in parts {
        if part.read.is_some()
            && let Some(callback) = part.on_timeout.take()
        {
            callback();
        }
    }
}

impl RecipientSessionDirectory for CombinedRecipientSessionDirectory {
    fn saved_delivery<'a>(
        &'a self,
        id: &'a SessionId,
        kind: DeliveryKind,
    ) -> SavedDeliveryRead<'a> {
        Box::pin(async move {
            let managed = self
                .sources
                .managed_providers
                .saved_delivery(id, kind)
                .await;
            if managed == SavedDelivery::Closed {
                return managed;
            }
            let mut answer = managed;
            for source in self
                .admitted_interactive
                .iter()
                .chain(std::iter::once(&self.sources.codex))
            {
                match source.saved_delivery(id, kind).await {
                    SavedDelivery::Closed => return SavedDelivery::Closed,
                    SavedDelivery::Unavailable => answer = SavedDelivery::Unavailable,
                    SavedDelivery::Unrestricted => {}
                }
            }
            answer
        })
    }

    fn query_recipient_session<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(self.query(session_id, None, None, std::future::pending()))
    }

    fn query_until<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        clock: &'lookup dyn RuntimeClock,
        deadline: ClockInstant,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(self.query(
            session_id,
            Some(deadline),
            None,
            clock.sleep_until(deadline),
        ))
    }

    fn query_until_or_known<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
        clock: &'lookup dyn RuntimeClock,
        known_deadline: ClockInstant,
        deadline: ClockInstant,
    ) -> Pin<Box<dyn Future<Output = RecipientSessionAnswer> + Send + 'lookup>> {
        Box::pin(self.query(
            session_id,
            Some(deadline),
            Some(Box::pin(clock.sleep_until(known_deadline))),
            clock.sleep_until(deadline),
        ))
    }
}

#[cfg(test)]
#[path = "recipient_sessions_test.rs"]
mod tests;
