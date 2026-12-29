//! Local authority carried from a committed inbox claim to a managed writer.

pub use crate::handover::EmptyNoticeClaim;
use crate::handover::NoticeWriteOutcome;
pub use crate::outcome_summary::WriteOutcomeSummary;
use router_clock::{ClockInstant, RuntimeClock};
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{future::Future, pin::Pin, sync::Arc};
use switchboard_machine_core_store::BoardNoticeHandoffRow;
pub use switchboard_machine_core_store::NoticeAttemptId;
use tokio::sync::watch;
use workspace_ids::WorkspaceId;
pub use workspace_ids::{MachineId, MessageId, SessionRef};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoticeDeferred {
    NotOpen,
    NoWayIn,
    WaitingForApproval,
    UnprovedRecipient,
    WaitingForSession,
    RunChanged,
}

pub type NoticeFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub use central_link_protocol::keep_warm_rpc::HarnessKind;

pub trait AdmittedEndpoint: Send + Sync {
    fn endpoint<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Option<HarnessKind>, ()>>;
}

/// Only after all delivery routes have said the session is absent can the admitted
/// program distinguish a closed session from one we cannot reach from outside.
pub async fn after_routes_not_open(
    directory: &dyn AdmittedEndpoint,
    target: &SessionRef,
) -> NoticeDeferred {
    match directory.endpoint(target).await {
        Ok(Some(HarnessKind::Antigravity | HarnessKind::Codex | HarnessKind::Cursor)) => {
            NoticeDeferred::NoWayIn
        }
        Ok(Some(HarnessKind::Claude) | None) => NoticeDeferred::NotOpen,
        Err(()) => NoticeDeferred::UnprovedRecipient,
    }
}

/// A writer for an exact managed session run and a claimed notice.
pub trait ManagedNoticeRun: Send {
    fn offer(self: Box<Self>, notice: ClaimedNotice) -> NoticeFuture<'static, NoticeWriteOutcome>;
}

pub trait ManagedNoticePort: Send + Sync {
    fn fallback_nudge(&self) -> Option<&dyn crate::fallback_nudge::FallbackNudgePort> {
        None
    }

    fn ready<'a>(
        &'a self,
        target: &'a SessionRef,
    ) -> NoticeFuture<'a, Result<Box<dyn ManagedNoticeRun>, NoticeDeferred>>;
}

/// The custody unit holds the close side. A writer holds a read guard through
/// the synchronous take, so retirement and writer take have one order.
pub struct NoticeAuthority(watch::Sender<bool>, #[cfg(debug_assertions)] AtomicUsize);

impl NoticeAuthority {
    pub fn new() -> Self {
        Self(
            watch::Sender::new(true),
            #[cfg(debug_assertions)]
            AtomicUsize::new(0),
        )
    }

    pub fn close(&self) {
        self.0
            .send_if_modified(|live| std::mem::replace(live, false));
    }

    #[cfg(debug_assertions)]
    #[must_use]
    pub fn read_guard_held_for_test(&self) -> bool {
        self.1.load(Ordering::Acquire) != 0
    }
}

/// Borrows the actual watch guard, so this witness cannot outlive the lock.
#[cfg(debug_assertions)]
struct HeldNoticeRead<'guard, 'watch> {
    _held: &'guard watch::Ref<'watch, bool>,
    count: &'guard AtomicUsize,
}

#[cfg(debug_assertions)]
impl<'guard, 'watch> HeldNoticeRead<'guard, 'watch> {
    fn new(held: &'guard watch::Ref<'watch, bool>, count: &'guard AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self { _held: held, count }
    }
}

#[cfg(debug_assertions)]
impl Drop for HeldNoticeRead<'_, '_> {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Default for NoticeAuthority {
    fn default() -> Self {
        Self::new()
    }
}

/// What a claimed notice writes into its session.
enum NoticeContents {
    /// Direct messages waiting in the inbox; the notice names only their count.
    WaitingMessages(Vec<MessageId>),
    /// Board notices Central wrote at the session's cadence; the notice names how many board
    /// changes they carry and in which workspaces.
    BoardChanges {
        notices: Vec<MessageId>,
        changes: usize,
        workspaces: Vec<WorkspaceId>,
    },
    /// The sender's own outbox outcomes settled since the last minute mark (R13).
    WriteOutcomes(WriteOutcomeSummary),
}

/// One durable claim for one session.
pub struct ClaimedNotice {
    pickup: Arc<tokio::sync::Notify>,
    target: SessionRef,
    attempt: NoticeAttemptId,
    contents: NoticeContents,
    not_after: ClockInstant,
    /// A direct message's delivery cutoff. A board notice has none.
    expires_at: Option<workspace_model::Timestamp>,
    authority: Arc<NoticeAuthority>,
}

impl ClaimedNotice {
    pub fn new(
        target: SessionRef,
        attempt: NoticeAttemptId,
        messages: Vec<MessageId>,
        not_after: ClockInstant,
        expires_at: workspace_model::Timestamp,
        authority: Arc<NoticeAuthority>,
    ) -> Result<Self, EmptyNoticeClaim> {
        if messages.is_empty() {
            return Err(EmptyNoticeClaim);
        }
        Ok(Self {
            target,
            attempt,
            contents: NoticeContents::WaitingMessages(messages),
            not_after,
            expires_at: Some(expires_at),
            authority,
            pickup: Arc::default(),
        })
    }

    /// A claim that tells its session about the board notices claimed for it, as one notice.
    /// A board notice without changes is not a notice: Central never writes one, so a claim
    /// holding one is refused rather than told as activity that has no changes behind it.
    pub fn board(
        target: SessionRef,
        attempt: NoticeAttemptId,
        notices: &[BoardNoticeHandoffRow],
        not_after: ClockInstant,
        authority: Arc<NoticeAuthority>,
    ) -> Result<Self, EmptyNoticeClaim> {
        if notices.is_empty() || notices.iter().any(|notice| notice.items.is_empty()) {
            return Err(EmptyNoticeClaim);
        }
        let mut workspaces: Vec<WorkspaceId> = Vec::new();
        for item in notices.iter().flat_map(|notice| &notice.items) {
            if !workspaces.contains(&item.workspace_id) {
                workspaces.push(item.workspace_id.clone());
            }
        }
        Ok(Self {
            target,
            attempt,
            contents: NoticeContents::BoardChanges {
                notices: notices
                    .iter()
                    .map(|notice| notice.message_id.clone())
                    .collect(),
                changes: notices.iter().map(|notice| notice.items.len()).sum(),
                workspaces,
            },
            not_after,
            expires_at: None,
            authority,
            pickup: Arc::default(),
        })
    }

    /// A claim that tells a sender session, in one short entry, how its writes settled since
    /// the last minute mark. A summary with nothing in it is not a notice.
    pub fn outcomes(
        target: SessionRef,
        attempt: NoticeAttemptId,
        summary: WriteOutcomeSummary,
        not_after: ClockInstant,
        authority: Arc<NoticeAuthority>,
    ) -> Result<Self, EmptyNoticeClaim> {
        if summary.is_empty() {
            return Err(EmptyNoticeClaim);
        }
        Ok(Self {
            target,
            attempt,
            contents: NoticeContents::WriteOutcomes(summary),
            not_after,
            expires_at: None,
            authority,
            pickup: Arc::default(),
        })
    }

    pub(crate) fn pickup_signal(&self) -> Arc<tokio::sync::Notify> {
        self.pickup.clone()
    }
    /// The managed writer took this steer. Only the later pickup can earn Seen.
    pub fn steer_taken(&self) {
        self.pickup.notify_one();
    }
    pub fn target(&self) -> &SessionRef {
        &self.target
    }

    pub fn attempt(&self) -> NoticeAttemptId {
        self.attempt
    }

    /// How many inbox messages, board notices or write outcomes the claim covers.
    pub fn count(&self) -> usize {
        match &self.contents {
            NoticeContents::WaitingMessages(messages) => messages.len(),
            NoticeContents::BoardChanges { notices, .. } => notices.len(),
            NoticeContents::WriteOutcomes(summary) => summary.count(),
        }
    }

    /// The board notices this claim covers, when it is a board notice.
    pub fn board_notices(&self) -> &[MessageId] {
        match &self.contents {
            NoticeContents::BoardChanges { notices, .. } => notices,
            NoticeContents::WaitingMessages(_) | NoticeContents::WriteOutcomes(_) => &[],
        }
    }

    /// The write outcomes this claim covers, when it is an outcome entry.
    pub fn write_outcomes(&self) -> Option<&WriteOutcomeSummary> {
        match &self.contents {
            NoticeContents::WriteOutcomes(summary) => Some(summary),
            NoticeContents::WaitingMessages(_) | NoticeContents::BoardChanges { .. } => None,
        }
    }

    pub fn text(&self) -> String {
        match &self.contents {
            NoticeContents::WaitingMessages(messages) => {
                let count = messages.len();
                let noun = if count == 1 { "message" } else { "messages" };
                format!("You have {count} new {noun}. Read them with message_inbox.")
            }
            NoticeContents::BoardChanges {
                changes,
                workspaces,
                ..
            } => board_notice_text(*changes, workspaces),
            NoticeContents::WriteOutcomes(summary) => summary.format_text(),
        }
    }

    pub fn not_after(&self) -> ClockInstant {
        self.not_after
    }

    pub fn can_take_at(
        &self,
        clock: &dyn RuntimeClock,
        taken_at: workspace_model::Timestamp,
    ) -> bool {
        clock.monotonic_now() < self.not_after
            && self
                .expires_at
                .is_none_or(|expires_at| taken_at < expires_at)
    }

    /// Run the synchronous writer operation only while the custody unit
    /// retains authority. The closure must not perform async work.
    pub fn while_live<T>(&self, take: impl FnOnce() -> T) -> Option<T> {
        let live = self.authority.0.borrow();
        #[cfg(debug_assertions)]
        let _guard_witness = HeldNoticeRead::new(&live, &self.authority.1);
        if !*live {
            return None;
        }
        Some(take())
    }
}

/// The words a session reads for its board notices: how many changes, where, and the tool that
/// lists them.
fn board_notice_text(changes: usize, workspaces: &[WorkspaceId]) -> String {
    let read = "Read them with inbox_fetch.";
    let place = match workspaces {
        [] => String::new(),
        [workspace] => format!(" in workspace {workspace}"),
        several => format!(
            " in workspaces {}",
            several
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    // A claim always carries at least one change (see `ClaimedNotice::board`).
    match changes {
        1 => format!("You have 1 new board change{place}. {read}"),
        many => format!("You have {many} new board changes{place}. {read}"),
    }
}

#[cfg(test)]
#[path = "handover_notice_test.rs"]
mod tests;
