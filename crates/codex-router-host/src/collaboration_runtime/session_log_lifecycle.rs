//! The session log's end of one Host run: the writer, draft journal and approval log
//! effects. Everything that saves through the log (provider sessions, the message system and
//! custody's forces and closes) drains before the writer stops, so an ordinary close made
//! during a clean shutdown is saved rather than cut off.

use std::{io, sync::Arc};

use switchboard_session_events::{DraftJournalWriter, SessionLogWriterTask};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::approval_startup::ApprovalLogEffects;

pub(super) struct SessionLogLifecycle {
    /// Approval custody's open-forces and closes, each one task the Host waits for.
    approval_log_effects: ApprovalLogEffects,
    /// Stops only the writer, never before the log's users have drained.
    writer_stop: CancellationToken,
    writer: JoinSet<()>,
    draft_stop: CancellationToken,
    drafts: JoinSet<()>,
}

impl SessionLogLifecycle {
    /// The journal needs the writer until its last in-flight tick finishes.
    pub(super) fn start(
        writer_task: SessionLogWriterTask,
        draft_journal: Arc<DraftJournalWriter>,
    ) -> Self {
        let writer_stop = CancellationToken::new();
        let mut writer = JoinSet::new();
        writer.spawn(writer_task.run(writer_stop.clone()));
        let draft_stop = CancellationToken::new();
        let mut drafts = JoinSet::new();
        drafts.spawn(draft_journal.run(draft_stop.clone()));
        Self {
            drafts,
            draft_stop,
            approval_log_effects: ApprovalLogEffects::default(),
            writer_stop,
            writer,
        }
    }

    /// The owner every approval log effect is spawned under.
    pub(super) fn approval_log_effects(&self) -> ApprovalLogEffects {
        self.approval_log_effects.clone()
    }

    /// Keeps approval custody alive from the start of a clean stop until the log has stopped,
    /// so the stop can still ask it for the closes it keeps.
    pub(super) fn keep_approval_custody(
        &self,
    ) -> Option<std::sync::Arc<dyn switchboard_approval_custody::ApprovalWaitForceCallbacks>> {
        self.approval_log_effects.keep_custody()
    }

    /// Resolves only if the writer or draft journal ends while the Host still runs.
    pub(super) async fn writer_stopped(&mut self) -> io::Error {
        tokio::select! {
            Some(result) = self.writer.join_next() => match result {
                Err(_) => io::Error::other("the session log writer task failed"),
                Ok(()) => io::Error::other("the session log writer stopped unexpectedly"),
            },
            Some(result) = self.drafts.join_next() => match result {
                Err(_) => io::Error::other("the draft journal task failed"),
                Ok(()) => io::Error::other("the draft journal stopped unexpectedly"),
            },
            else => std::future::pending().await,
        }
    }

    /// Waits for every approval log effect, retries every close custody kept and waits for
    /// that retry, then stops the writer and waits for it. The writer stops either way; the
    /// stop fails when a wait's close was left unsaved.
    pub(super) async fn drain_then_stop(&mut self) -> io::Result<()> {
        let closes = self.approval_log_effects.finish().await;
        let mut failure = closes.err().map(io::Error::other);
        self.draft_stop.cancel();
        while let Some(result) = self.drafts.join_next().await {
            if result.is_err() {
                failure.get_or_insert(io::Error::other("the draft journal task failed"));
            }
        }
        self.writer_stop.cancel();
        while let Some(result) = self.writer.join_next().await {
            if result.is_err() {
                failure.get_or_insert(io::Error::other("the session log writer task failed"));
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// Stops the writer without draining, for a runtime dropped without `shutdown`.
    pub(super) fn stop_writer(&self) {
        self.draft_stop.cancel();
        self.writer_stop.cancel();
    }
}

#[cfg(test)]
#[path = "session_log_lifecycle_test.rs"]
mod tests;
