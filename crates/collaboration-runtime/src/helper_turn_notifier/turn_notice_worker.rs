#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Single non-blocking worker that turns observed helper turn facts into silent outbox writes.

use super::{
    turn_notice_decision::{HelperNoticeDecision, HelperTurnTracker, decide_notice},
    turn_notice_ports::{HelperParentResolution, HelperTurnFact, HelperTurnNoticePorts},
};
use session_event_model::InputId;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

enum NotifierCommand {
    RegisterQuietInput(InputId),
    ForgetQuietInput(InputId),
    Fact(HelperTurnFact),
    StopForRouterShutdown,
}

/// Non-blocking handle shared by session-log observers, quiet-input submitters, restart repair,
/// and Codex prompt terminals. Never awaits or blocks the caller.
#[derive(Clone)]
pub struct HelperTurnNotifier {
    commands: mpsc::UnboundedSender<NotifierCommand>,
    closed: Arc<AtomicBool>,
    stop_waiting: CancellationToken,
}

/// The single worker task owning [`HelperTurnTracker`] and calling [`HelperTurnNoticePorts`].
pub struct HelperTurnNotifierTask {
    commands: mpsc::UnboundedReceiver<NotifierCommand>,
    closed: Arc<AtomicBool>,
    tracker: HelperTurnTracker,
    ports: Arc<dyn HelperTurnNoticePorts>,
}

impl HelperTurnNotifier {
    /// Creates one notifier handle and its single worker task.
    #[must_use]
    pub fn pair(ports: Arc<dyn HelperTurnNoticePorts>) -> (Self, HelperTurnNotifierTask) {
        let (notifier, inbox) = Self::channel();
        (notifier, inbox.into_task(ports))
    }

    /// Creates a handle paired with a deferred receiver so early composition points (provider
    /// hub, keep-warm, Codex ACP listener) can hold the handle before message ports are built.
    #[must_use]
    pub fn channel() -> (Self, HelperTurnNotifierInbox) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let closed = Arc::new(AtomicBool::new(false));
        (
            Self {
                commands: sender,
                closed: Arc::clone(&closed),
                stop_waiting: CancellationToken::new(),
            },
            HelperTurnNotifierInbox {
                commands: receiver,
                closed,
            },
        )
    }

    /// Token cancelled only when [`Self::stop_for_router_shutdown`] is called, so startup
    /// waits on front settlement wake immediately during Router shutdown without aborting writes.
    #[must_use]
    pub fn stop_waiting_token(&self) -> CancellationToken {
        self.stop_waiting.clone()
    }

    /// Registers a quiet-starting `InputId` (keep-warm or accepted-outcomes-only) BEFORE submit.
    pub fn register_quiet_input(&self, input_id: InputId) {
        if !self.closed.load(Ordering::Acquire) {
            let _ = self
                .commands
                .send(NotifierCommand::RegisterQuietInput(input_id));
        }
    }

    /// Drops a quiet `InputId` whose submit was refused.
    pub fn forget_quiet_input(&self, input_id: InputId) {
        if !self.closed.load(Ordering::Acquire) {
            let _ = self
                .commands
                .send(NotifierCommand::ForgetQuietInput(input_id));
        }
    }

    /// Hands one ordered turn fact to the worker without waiting.
    pub fn observe_fact(&self, fact: HelperTurnFact) {
        if !self.closed.load(Ordering::Acquire) {
            let _ = self.commands.send(NotifierCommand::Fact(fact));
        }
    }

    /// Hands one open turn closed by startup repair (`repair_open_work`) to the worker.
    pub fn observe_restart_interrupted(
        &self,
        session_id: String,
        turn_id: String,
        started_at_ms: i64,
    ) {
        self.observe_fact(HelperTurnFact::RestartInterrupted {
            session_id,
            turn_id,
            started_at_ms,
        });
    }

    /// Tells the worker the Router is stopping: stops accepting new facts, wakes any startup
    /// front wait, works off everything already queued, then writes `"was cut off because the
    /// Router stopped"` for every open non-quiet turn and exits cleanly.
    pub fn stop_for_router_shutdown(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.stop_waiting.cancel();
            let _ = self.commands.send(NotifierCommand::StopForRouterShutdown);
        }
    }
}

/// Unbound receiving end of [`HelperTurnNotifier::channel`], attached once Host ports exist.
pub struct HelperTurnNotifierInbox {
    commands: mpsc::UnboundedReceiver<NotifierCommand>,
    closed: Arc<AtomicBool>,
}

impl HelperTurnNotifierInbox {
    #[must_use]
    pub fn into_task(self, ports: Arc<dyn HelperTurnNoticePorts>) -> HelperTurnNotifierTask {
        HelperTurnNotifierTask {
            commands: self.commands,
            closed: self.closed,
            tracker: HelperTurnTracker::new(),
            ports,
        }
    }
}

impl HelperTurnNotifierTask {
    /// Processes queued commands in strict FIFO order until [`HelperTurnNotifier::stop_for_router_shutdown`]
    /// is processed (after writing cut-off notices for all open non-quiet turns) or all handles drop.
    pub async fn run(mut self) {
        while let Some(command) = self.commands.recv().await {
            match command {
                NotifierCommand::RegisterQuietInput(input_id) => {
                    self.tracker.register_quiet_input(input_id);
                }
                NotifierCommand::ForgetQuietInput(input_id) => {
                    self.tracker.forget_quiet_input(&input_id);
                }
                NotifierCommand::Fact(fact) => {
                    let Some(candidate) = self.tracker.observe(fact) else {
                        continue;
                    };
                    let stopping = self.closed.load(Ordering::Acquire);
                    self.dispatch_candidate(candidate, stopping).await;
                }
                NotifierCommand::StopForRouterShutdown => {
                    let drain = self.tracker.drain_open_for_router_stop();
                    for (session_id, turn_id) in drain.stale_older_turns {
                        tracing::warn!(
                            helper_session = %session_id,
                            %turn_id,
                            "skipping older still-open helper turn at Router stop; only newest open turn is notified"
                        );
                    }
                    for candidate in drain.candidates {
                        self.dispatch_candidate(candidate, true).await;
                    }
                    return;
                }
            }
        }
    }

    async fn dispatch_candidate(
        &self,
        candidate: super::turn_notice_decision::HelperTurnEndedCandidate,
        stopping: bool,
    ) {
        let (helper, parent) = match self
            .ports
            .resolve_parent(&candidate.session_id, stopping)
            .await
        {
            HelperParentResolution::Resolved { helper, parent } => (helper, parent),
            HelperParentResolution::NotApplicable => return,
            HelperParentResolution::Unreadable(reason) => {
                tracing::warn!(
                    helper_session = %candidate.session_id,
                    turn_id = %candidate.turn_id,
                    %reason,
                    "helper turn-ended notice skipped because delegate parent could not be read"
                );
                return;
            }
        };
        let title = if matches!(
            parent,
            super::turn_notice_ports::HelperParentLookup::Session(_)
        ) {
            self.ports.helper_title(&candidate.session_id).await
        } else {
            None
        };
        match decide_notice(&candidate, &helper, parent, title.as_deref()) {
            HelperNoticeDecision::Skip => {}
            HelperNoticeDecision::LogUnreadableParent { reason } => {
                tracing::warn!(
                    helper = %helper.session_id.as_str(),
                    turn_id = %candidate.turn_id,
                    %reason,
                    "helper turn-ended notice skipped because delegate parent could not be read"
                );
            }
            HelperNoticeDecision::Send(write) => {
                let helper_id = write.helper.session_id.as_str().to_owned();
                let parent_id = write.parent.session_id.as_str().to_owned();
                let request_id = write.request_id.clone();
                if let Err(reason) = self.ports.send_notice(write, stopping).await {
                    tracing::warn!(
                        helper = %helper_id,
                        parent = %parent_id,
                        %request_id,
                        %reason,
                        "helper turn-ended notice could not be written to outbox"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "turn_notice_worker_test.rs"]
mod tests;
