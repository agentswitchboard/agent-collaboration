#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Tells a session that nobody refused its asks (T-0185), for a program that
//! shows every ask without an answer as a refusal.
//!
//! The harness reports each such ask, and every change of a run's open asks,
//! from inside approval custody. The report is only noted here. One watcher per
//! run then sends the message when the pure policy
//! (`provider_session_machines::unanswered_ask_queue`) says that the run can
//! take it: into the running turn, or as a new turn of an idle run. A session
//! that isn't live is never loaded for it, and nothing is saved.
//!
//! With agy 1.6.4 it is mostly a new turn. agy takes the answer a moment after
//! it is sent, so the first try is mostly refused; the turn ends within
//! milliseconds of the denial, and the kept message goes out after that end. It
//! joins the running turn only if agy has already reported the tool's next
//! status (UW-23).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use acp_client_runtime::approval_bridge::{
    AskingRun, OpenAskCount, UnansweredAsk, UnansweredAskSink, correction_message,
};
use collaboration_protocol::{SessionId, SessionRef};
use provider_session_machines::{
    SessionGeneration,
    approval_notice_queue::DrainSettlement,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{OwnerIncarnation, SessionSnapshot},
    session_turn_machine::SessionTurn,
    unanswered_ask_queue::{
        AttemptEnding, MessagePlacement, NoteKept, RunView, UnansweredAskNotes, WatcherStep,
    },
};
use tokio::sync::watch;

use super::provider_approval_notice_delivery::ParentRun;
use crate::{
    external_provider_supervisor::HostSupervisor,
    session_owner_notice::{NoticePlacement, notice_waits_for_session},
};

/// Runs of one session in the order they began.
type RunOrder = (OwnerIncarnation, SessionGeneration);

type LiveSession = (
    SessionRef,
    watch::Receiver<SessionSnapshot>,
    watch::Receiver<u64>,
);

type Notes = UnansweredAskNotes<String, RunOrder, UnansweredAsk>;

/// One endpoint connection's unanswered asks.
#[derive(Clone)]
struct UnansweredAskDelivery(Arc<EndpointNotes>);

struct EndpointNotes {
    /// Weak: the supervisor owns the connections that hold this sink.
    supervisor: Weak<HostSupervisor>,
    notes: Mutex<Notes>,
    /// Wakes the watchers after a report, which no session snapshot shows.
    reported: watch::Sender<()>,
    /// How each attempt ended, once the policy has it.
    #[cfg(test)]
    settled: watch::Sender<Vec<AttemptEnding>>,
}

impl HostSupervisor {
    /// The sink for one endpoint connection.
    pub(crate) fn unanswered_ask_sink(supervisor: Weak<Self>) -> Arc<dyn UnansweredAskSink> {
        Arc::new(UnansweredAskDelivery::of(supervisor))
    }
}

impl UnansweredAskDelivery {
    fn of(supervisor: Weak<HostSupervisor>) -> Self {
        Self::with_notes(supervisor, Notes::default())
    }

    #[cfg(test)]
    fn with_max_batch_bytes(supervisor: Weak<HostSupervisor>, max_batch_bytes: usize) -> Self {
        Self::with_notes(supervisor, Notes::with_max_batch_bytes(max_batch_bytes))
    }

    fn with_notes(supervisor: Weak<HostSupervisor>, notes: Notes) -> Self {
        Self(Arc::new(EndpointNotes {
            supervisor,
            notes: Mutex::new(notes),
            reported: watch::Sender::new(()),
            #[cfg(test)]
            settled: watch::Sender::default(),
        }))
    }
}

impl UnansweredAskSink for UnansweredAskDelivery {
    fn ask_ended_without_answer(&self, run: AskingRun, ask: UnansweredAsk) {
        let session = run.provider_session_id;
        let run = (run.incarnation, run.generation);
        let kept = self.notes().ask_ended(&session, run, ask);
        self.0.reported.send_replace(());
        match kept {
            NoteKept::StartWatcher => {
                let delivery = self.clone();
                tokio::spawn(async move { delivery.tell_when_ready(session, run).await });
            }
            NoteKept::Watched | NoteKept::Stale => {}
        }
    }

    fn open_asks_changed(&self, count: OpenAskCount) {
        self.notes().open_asks(
            &count.run.provider_session_id,
            (count.run.incarnation, count.run.generation),
            count.open,
            count.order,
        );
        self.0.reported.send_replace(());
    }
}

impl UnansweredAskDelivery {
    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.0.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Watches `run` until its notes are told or the run is gone. It looks again
    /// only after the run or its open asks changed, or a send that held the
    /// session is over, which neither of them shows.
    async fn tell_when_ready(self, session: String, run: RunOrder) {
        let mut reported = self.0.reported.subscribe();
        let Some((target, mut snapshots, mut releases)) = self.live_session(&session, run) else {
            return self.notes().discard(&session, run);
        };
        loop {
            reported.borrow_and_update();
            // Both are seen here, before a submission, so what happens during one is
            // reported once it has settled.
            if releases.has_changed().unwrap_or(false) {
                releases.borrow_and_update();
                self.notes().hold_released(&session, run);
            }
            if snapshots.has_changed().unwrap_or(false) {
                self.notes().run_changed(&session, run);
            }
            let snapshot = snapshots.borrow_and_update().clone();
            let Some(view) = run_view(&snapshot, run) else {
                return self.notes().discard(&session, run);
            };
            let step = self.notes().next_step(&session, run, view);
            match step {
                WatcherStep::Stop => return,
                WatcherStep::Wait => {
                    let watched = tokio::select! {
                        changed = snapshots.changed() => {
                            self.notes().run_changed(&session, run);
                            changed
                        }
                        changed = releases.changed() => {
                            self.notes().hold_released(&session, run);
                            changed
                        }
                        changed = reported.changed() => changed,
                    };
                    if watched.is_err() {
                        return self.notes().discard(&session, run);
                    }
                }
                WatcherStep::Send { batch, placement } => {
                    let text = correction_message(batch.listed(), batch.more());
                    let ending = self.send(&target, &snapshot, run.1, placement, text).await;
                    self.notes().settle(&session, run, batch, ending);
                    #[cfg(test)]
                    self.0.settled.send_modify(|settled| settled.push(ending));
                }
            }
        }
    }

    /// The live session of `run`, its snapshots and the releases of its endpoint's
    /// sends, never loading one.
    fn live_session(&self, session: &str, run: RunOrder) -> Option<LiveSession> {
        let id = SessionId::try_from(session.to_owned()).ok()?;
        let supervisor = self.0.supervisor.upgrade()?;
        supervisor
            .session_snapshots_for_id(id)
            .find(|(_, _, snapshot)| run_view(snapshot, run).is_some())
            .map(|(target, snapshots, _)| {
                let releases = supervisor.dispatch_eligibility(&target.endpoint);
                (target, snapshots, releases)
            })
    }

    async fn send(
        &self,
        target: &SessionRef,
        snapshot: &SessionSnapshot,
        generation: SessionGeneration,
        placement: MessagePlacement,
        text: String,
    ) -> AttemptEnding {
        let Some(supervisor) = self.0.supervisor.upgrade() else {
            return AttemptEnding::NotTaken;
        };
        let run = ParentRun {
            owner: snapshot.owner,
            generation,
        };
        let placement = match placement {
            MessagePlacement::IntoTurn(turn) => NoticePlacement::Steer(turn),
            MessagePlacement::NewTurn => NoticePlacement::Direct,
        };
        let ending = supervisor
            .submit_text_on_observed_run(target, run, placement, text)
            .await;
        match ending.settlement {
            DrainSettlement::Accepted | DrainSettlement::Uncertain => AttemptEnding::PerhapsTaken,
            DrainSettlement::BusyRace if ending.wait_for_hold_release => {
                AttemptEnding::HeldByEarlierSend
            }
            DrainSettlement::BusyRace if ending.run_was_busy => AttemptEnding::RunBusy,
            DrainSettlement::BusyRace | DrainSettlement::Definite | DrainSettlement::Terminal => {
                AttemptEnding::NotTaken
            }
        }
    }
}

/// What `snapshot` shows of `run`, or `None` once it is no longer the live run.
fn run_view(snapshot: &SessionSnapshot, (incarnation, generation): RunOrder) -> Option<RunView> {
    if snapshot.owner.incarnation != incarnation
        || snapshot.lifecycle != (SessionLifecycle::Live { generation })
    {
        return None;
    }
    let (turn, takes_message) = match snapshot.turn {
        SessionTurn::Idle => (
            None,
            !snapshot.setting_in_progress && snapshot.queue.is_empty(),
        ),
        SessionTurn::Running { turn } => (Some(turn), true),
        SessionTurn::Cancelling { turn, .. } => (Some(turn), false),
    };
    Some(RunView {
        turn,
        last_ended: snapshot.last_live_turn.as_ref().map(|ended| ended.turn),
        takes_message: takes_message && !notice_waits_for_session(snapshot),
    })
}

#[cfg(test)]
#[path = "provider_unanswered_ask_delivery_test.rs"]
mod tests;
