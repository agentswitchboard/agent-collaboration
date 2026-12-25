//! A single wake for all sessions waiting for a successful write. Keep
//! interest until taken so a later save cannot hide an earlier recovery.
//! The watch version advances only when a registered session becomes ready.
use super::{SessionLogKey, SessionLogMemberOutcome, SessionLogWriter, WriterRequest};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct RecordingProgress {
    sessions: BTreeMap<SessionLogKey, bool>,
}

impl SessionLogWriter {
    /// Wait for a successful save of this session or recovery of the file.
    pub fn wait_for_recording(&self, session: &SessionLogKey) {
        self.progress.send_if_modified(|progress| {
            progress.sessions.insert(session.clone(), false);
            false
        });
    }

    /// A fresh dispatch supersedes an earlier wait.
    pub fn clear_recording_wait(&self, session: &SessionLogKey) {
        self.progress.send_if_modified(|progress| {
            progress.sessions.remove(session);
            false
        });
    }

    pub(super) fn recording_advanced(
        &self,
        file_recovered: bool,
        group: &[WriterRequest],
        outcomes: &[Option<SessionLogMemberOutcome>],
    ) {
        self.progress.send_if_modified(|progress| {
            if progress.sessions.is_empty() {
                return false;
            }
            let mut changed = false;
            if file_recovered {
                for ready in progress.sessions.values_mut() {
                    changed |= !*ready;
                    *ready = true;
                }
            } else {
                for (request, outcome) in group.iter().zip(outcomes) {
                    if matches!(
                        outcome,
                        Some(
                            SessionLogMemberOutcome::EventsSaved { .. }
                                | SessionLogMemberOutcome::DraftSaved(_)
                        )
                    ) && let Some(ready) = progress.sessions.get_mut(request.session())
                    {
                        changed |= !*ready;
                        *ready = true;
                    }
                }
            }
            changed
        });
    }

    /// The next set of sessions to reconsider. The single consumer takes a
    /// wake under the session owner's lock before attempting delivery.
    pub async fn recording_wakes(&self) -> Vec<SessionLogKey> {
        let mut progress = self.progress.subscribe();
        loop {
            let ready = progress
                .borrow_and_update()
                .sessions
                .iter()
                .filter(|(_, ready)| **ready)
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            if !ready.is_empty() || progress.changed().await.is_err() {
                return ready;
            }
        }
    }

    /// A manual dispatch may already have used or replaced the wake.
    pub fn take_recording_wake(&self, session: &SessionLogKey) -> bool {
        // Use the same lock order as record_health. Trouble may have
        // returned while a dispatch was waiting for its session lock.
        let health = self.health_state();
        let current = !health
            .of_session(session, self.clock.monotonic_now(), self.budget)
            .is_behind();
        let mut taken = false;
        self.progress.send_if_modified(|progress| {
            if progress.sessions.get(session) == Some(&true) {
                if current {
                    progress.sessions.remove(session);
                    taken = true;
                } else {
                    progress.sessions.insert(session.clone(), false);
                }
            }
            false
        });
        taken
    }
}
