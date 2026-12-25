//! Per-session save accounting shared across publisher replacements.
use crate::{
    SaveStatus,
    save_book::{SaveBook, SaveKey},
    save_machine::{GiveUpReason, SaveRefusal},
};
use router_clock::RuntimeClock;
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

const REPORT_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Progress {
    book: SaveBook,
    reported: bool,
    monitoring: bool,
    reported_losses: usize,
}

pub struct SessionSaves {
    clock: Arc<dyn RuntimeClock>,
    session_id: String,
    progress: Mutex<Progress>,
    settled: Notify,
    pub(crate) stop_now: CancellationToken,
}

impl SessionSaves {
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>, session_id: String) -> Arc<Self> {
        Arc::new(Self {
            clock,
            session_id,
            progress: Mutex::default(),
            settled: Notify::new(),
            stop_now: CancellationToken::new(),
        })
    }

    #[must_use]
    pub fn status(&self) -> SaveStatus {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .book
            .status(self.clock.monotonic_now())
    }

    pub async fn settled(&self) {
        loop {
            let changed = self.settled.notified();
            if self
                .progress
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .book
                .is_empty()
            {
                return;
            }
            changed.await;
        }
    }

    pub fn request_immediate_stop(&self) {
        self.stop_now.cancel();
    }

    pub(crate) fn take(self: &Arc<Self>, definite: bool) -> SaveKey {
        let mut state = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        let start = self.clock.monotonic_now();
        let key = if definite {
            state.book.take(start)
        } else {
            state.book.reserve_candidate(start)
        };
        if !state.monitoring && !state.reported {
            state.monitoring = true;
            let saves = Arc::clone(self);
            tokio::spawn(async move {
                saves.monitor().await;
            });
        }
        key
    }

    async fn monitor(&self) {
        loop {
            let settled = self.settled.notified();
            let due = {
                let mut state = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
                self.report_age(&mut state);
                let Some(start) = state.book.oldest().filter(|_| !state.reported) else {
                    state.monitoring = false;
                    return;
                };
                start.after(REPORT_AFTER)
            };
            tokio::select! {
                () = self.clock.sleep_until(due) => {}
                () = settled => {}
            }
        }
    }

    fn report_age(&self, state: &mut Progress) {
        let now = self.clock.monotonic_now();
        if !state.reported
            && state
                .book
                .oldest()
                .is_some_and(|start| start.after(REPORT_AFTER) <= now)
        {
            state.reported = true;
            let status = state.book.status(now);
            tracing::warn!(target: "session_access",
                session_id = self.session_id.as_str(),
                waiting_publications = status.unsaved,
                oldest_unsaved_ms = status.oldest_unsaved_ms,
                "session record fell behind"
            );
        }
    }

    pub(crate) fn update<T>(&self, change: impl FnOnce(&mut SaveBook) -> T) -> T {
        let mut state = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        self.report_age(&mut state);
        // Only a report needs to search the backlog for the oldest retry.
        let had_unsaved = state.book.has_unsaved();
        let result = change(&mut state.book);
        if had_unsaved && !state.book.has_unsaved() {
            let after = state.book.status(self.clock.monotonic_now());
            if after.lost != 0 && (state.reported || state.reported_losses != after.lost) {
                state.reported_losses = after.lost;
                tracing::warn!(target: "session_access",
                    session_id = self.session_id.as_str(),
                    lost_batches = after.lost,
                    "session record is incomplete"
                );
            } else if state.reported {
                tracing::info!(target: "session_access",
                    session_id = self.session_id.as_str(),
                    "session record caught up"
                );
            }
            state.reported = false;
            self.settled.notify_waiters();
        }
        if state.book.is_empty() {
            self.settled.notify_waiters();
        }
        result
    }

    pub(crate) fn refuse(&self, key: SaveKey, reason: SaveRefusal) {
        self.update(|book| {
            book.resolve_candidate(key, true);
            if book.refused(key, reason) {
                tracing::warn!(target: "session_access",
                    session_id = self.session_id.as_str(),
                    reason = refusal_reason(reason),
                    "session record batch refused"
                );
            }
        });
    }

    pub(crate) fn give_up(&self, key: SaveKey, reason: GiveUpReason) {
        self.update(|book| {
            book.resolve_candidate(key, true);
            if book.give_up(key, reason) {
                match reason {
                    GiveUpReason::SecondStop => {}
                    GiveUpReason::WriterEnded => tracing::warn!(target: "session_access",
                        session_id = self.session_id.as_str(),
                        reason = "writerEnded",
                        "session record batch given up"
                    ),
                }
            }
        });
    }
}

fn refusal_reason(reason: SaveRefusal) -> &'static str {
    use crate::SessionLogEventRefusal as Log;

    match reason {
        SaveRefusal::Unplaceable => "unplaceable",
        SaveRefusal::SupersededBeforeIntake => "supersededBeforeIntake",
        SaveRefusal::Log(refusal) => match refusal {
            Log::UnknownSession => "unknownSession",
            Log::TurnAlreadyStarted => "turnAlreadyStarted",
            Log::TurnNotOpen => "turnNotOpen",
            Log::ItemAlreadyOpen => "itemAlreadyOpen",
            Log::ItemNotOpen => "itemNotOpen",
            Log::ItemNotFinished => "itemNotFinished",
            Log::WaitAlreadyOpened => "waitAlreadyOpened",
            Log::WaitNotOpen => "waitNotOpen",
            Log::WaitLinkMismatch => "waitLinkMismatch",
            Log::WaitWithoutRun => "waitWithoutRun",
            Log::DuplicateEventId => "duplicateEventId",
            Log::RequestOnRecord => "requestOnRecord",
            Log::RequestNotOnRecord => "requestNotOnRecord",
            Log::NotClaimable => "notClaimable",
            Log::EntryNotWaiting => "entryNotWaiting",
        },
    }
}

pub(crate) struct RetryDelay(Duration);
impl Default for RetryDelay {
    fn default() -> Self {
        Self(crate::BUSY_RECOVERY_PROBE_INTERVAL)
    }
}
impl RetryDelay {
    pub(crate) fn next_pause(&mut self) -> Duration {
        let pause = self.0;
        self.0 = (pause * 2).min(Duration::from_secs(5));
        pause
    }
}
