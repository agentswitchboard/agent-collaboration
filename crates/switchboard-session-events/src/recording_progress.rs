//! One listener for recording progress and session-local text retries. It
//! sleeps until the earliest deadline or a change to the set of wakes.
use super::{SessionLogKey, SessionLogMemberOutcome, SessionLogWriter, WriterRequest};
use crate::recording_health::{RecordingBehind, RecordingBehindReason};
use crate::session_saves::RetryDelay;
use router_clock::ClockInstant;
use std::collections::BTreeMap;
use workspace_ids::RequestId;

#[derive(Default)]
pub(super) struct RecordingProgress {
    sessions: BTreeMap<SessionLogKey, bool>,
    text: BTreeMap<SessionLogKey, TextRetry>,
}

struct TextRetry {
    request: RequestId,
    delay: RetryDelay,
    // Taking the wake consumes the deadline but preserves the next delay.
    due: Option<ClockInstant>,
}

impl RecordingProgress {
    fn ready_at(&self, now: ClockInstant) -> (Vec<SessionLogKey>, Option<ClockInstant>) {
        let mut ready: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, ready)| **ready)
            .map(|(key, _)| key.clone())
            .collect();
        let mut earliest = None;
        for (key, retry) in &self.text {
            if let Some(due) = retry.due {
                if due <= now {
                    if self.sessions.get(key) != Some(&true) {
                        ready.push(key.clone());
                    }
                } else {
                    earliest = Some(earliest.map_or(due, |old: ClockInstant| old.min(due)));
                }
            }
        }
        (ready, earliest)
    }
}

impl SessionLogWriter {
    /// Why this session's recording is behind, and for how long; `None` while it keeps up.
    #[must_use]
    pub fn recording_behind(&self, session: &SessionLogKey) -> Option<RecordingBehind> {
        if !*self.ready.borrow() {
            return Some(RecordingBehind {
                reason: RecordingBehindReason::Recovering,
                behind_for: None,
            });
        }
        self.health_state()
            .behind(session, self.clock.monotonic_now(), self.budget)
    }

    /// Ends when this session's recording keeps up, at once if it does already. Any number of
    /// callers may wait, beside the one that takes [`Self::recording_wakes`].
    pub async fn until_recording_current(&self, session: &SessionLogKey) {
        // Subscribed before the first look: what changes in between is seen by `changed`.
        let mut changes = self.may_be_current.subscribe();
        while self.recording_behind(session).is_some() {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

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

    /// Only the queue schedules this after a transient failure before claim.
    pub fn retry_waiting_text(&self, session: &SessionLogKey, request: &RequestId) {
        self.progress.send_if_modified(|progress| {
            progress.sessions.remove(session);
            let retries = &mut progress.text;
            let retry = retries.entry(session.clone()).or_insert_with(|| TextRetry {
                request: request.clone(),
                delay: RetryDelay::default(),
                due: None,
            });
            if retry.request != *request {
                retry.request = request.clone();
                retry.delay = RetryDelay::default();
            } else if retry.due.is_some() {
                return false;
            }
            retry.due = Some(self.clock.monotonic_now().after(retry.delay.next_pause()));
            true
        });
    }

    /// A removal cancels only the named prompt. A change of wait reason
    /// supersedes any outstanding text retry for the session.
    pub fn cancel_text_retry(&self, session: &SessionLogKey, target: Option<&RequestId>) -> bool {
        self.progress.send_if_modified(|progress| {
            if let Some(id) = target
                && !progress
                    .text
                    .get(session)
                    .is_some_and(|retry| retry.request == *id)
            {
                return false;
            }
            progress.text.remove(session).is_some()
        })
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
            if self.requests.is_closed() {
                return Vec::new();
            }
            let (ready, deadline) = progress
                .borrow_and_update()
                .ready_at(self.clock.monotonic_now());
            if !ready.is_empty() {
                return ready;
            }
            tokio::select! {
                () = self.requests.closed() => return Vec::new(),
                changed = progress.changed() => if changed.is_err() {return Vec::new()},
                () = async {
                    if let Some(due) = deadline {
                        self.clock.sleep_until(due).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
    }

    /// A manual dispatch may already have used or replaced the wake.
    pub fn take_recording_wake(&self, session: &SessionLogKey) -> bool {
        if self.requests.is_closed() {
            return false;
        }
        let now = self.clock.monotonic_now();
        // Use the same lock order as record_health. Trouble may have
        // returned while a dispatch was waiting for its session lock.
        let health = self.health_state();
        let current = !health.of_session(session, now, self.budget).is_behind();
        let mut taken = false;
        self.progress.send_if_modified(|progress| {
            if let Some(retry) = progress.text.get_mut(session)
                && retry.due.is_some_and(|due| due <= now)
            {
                retry.due = None;
                taken = true;
            } else if progress.sessions.get(session) == Some(&true) {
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
