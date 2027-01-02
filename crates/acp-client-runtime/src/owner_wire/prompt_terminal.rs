//! Complete the exact prompt reply through the reader or its fallback.

use crate::{LostSession, provider_prompt_result_codec::decode_prompt_result};
use agent_client_protocol::Error;
use provider_session_machines::{
    session_owner::{
        DispatchAuthorization, DispatchResult, PromptCompletion, ProviderWireFailureKind,
        WireOutcome,
    },
    session_turn_machine::TurnId,
};
use session_event_model::{LocalCause, StopReason};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use switchboard_harness_contracts::{ReservedWorkReply, WorkReply};
use tokio::sync::mpsc;

/// The turn ended as its stop reason says, but its reply text could not be captured.
const OUTPUT_NOT_CAPTURED: &str = "outputNotCaptured";

pub(crate) struct PromptTerminal {
    pub(crate) turn: TurnId,
    pub(crate) compact: bool,
    owned_reply: Option<PromptReply>,
}

struct PromptReply {
    quota: Option<Box<super::turn_quota::TurnQuota>>,
    authorization: DispatchAuthorization,
    wire_result: Option<Result<serde_json::Value, Error>>,
    completion: ReservedWorkReply,
    /// The agent's error reply says that it has lost the open session.
    lost_session: Option<LostSession>,
}

impl PromptTerminal {
    pub(super) fn new(
        turn: TurnId,
        compact: bool,
        authorization: DispatchAuthorization,
        wire_result: Option<Result<serde_json::Value, Error>>,
        completion: ReservedWorkReply,
    ) -> Self {
        Self {
            turn,
            compact,
            owned_reply: Some(PromptReply {
                quota: None,
                authorization,
                wire_result,
                completion,
                lost_session: None,
            }),
        }
    }

    pub(super) fn with_lost_session(mut self, lost_session: Option<LostSession>) -> Self {
        if let Some(reply) = &mut self.owned_reply {
            reply.lost_session = lost_session;
        }
        self
    }

    pub(super) fn with_quota(mut self, quota: Option<Box<super::turn_quota::TurnQuota>>) -> Self {
        if let Some(reply) = &mut self.owned_reply {
            reply.quota = quota;
        }
        self
    }
    pub(super) fn route(self, reader: Option<PromptTerminalSender>) {
        if let Some(reader) = reader {
            reader.send_or_finish(self);
        } else {
            self.finish_uncaptured();
        }
    }

    pub(crate) fn stop_reason(&self) -> Option<StopReason> {
        decode_prompt_result(
            self.owned_reply
                .as_ref()?
                .wire_result
                .as_ref()?
                .as_ref()
                .ok()?,
        )
        .ok()
    }

    /// The same terminal, ending with `wire_result`: the reply of the turn's
    /// last prompt RPC when a concurrent steer took the turn over.
    pub(super) fn with_wire_result(
        mut self,
        wire_result: Result<serde_json::Value, Error>,
    ) -> Self {
        if let Some(reply) = self.owned_reply.as_mut() {
            reply.wire_result = Some(wire_result);
            reply.lost_session = None;
        }
        self
    }

    /// The connection ended before the turn's last prompt RPC replied.
    pub(super) fn connection_lost(mut self) {
        if let Some(reply) = self.owned_reply.take() {
            reply.completion.send(WorkReply::ConnectionLost);
        }
    }

    /// The reader took everything the turn sent. An empty `response` is then the turn's own: it
    /// wrote no text.
    pub(crate) fn finish(mut self, response: String, local_cause: Option<LocalCause>) {
        if let Some(reply) = self.owned_reply.take() {
            reply.finish(response, local_cause);
        }
    }
}

impl PromptTerminal {
    /// Nobody is left to read what the turn sent, so its text is missing, not empty.
    fn finish_uncaptured(mut self) {
        if let Some(reply) = self.owned_reply.take() {
            reply.finish_uncaptured();
        }
    }
}

impl Drop for PromptTerminal {
    fn drop(&mut self) {
        if let Some(reply) = self.owned_reply.take() {
            reply.finish_uncaptured();
        }
    }
}

impl PromptReply {
    fn reject(self, failure: provider_session_machines::session_owner::ProviderWireFailure) {
        self.completion
            .send(WorkReply::Dispatch(DispatchResult::PromptFailed {
                authorization: self.authorization,
                failure,
            }));
    }
    fn finish(mut self, response: String, local_cause: Option<LocalCause>) {
        if let Some(mut turn) = self.quota.take() {
            match &self.wire_result {
                Some(Err(error)) if super::turn_quota::coded_exhaustion(error) => {
                    self.reject(turn.inspector.coded_exhaustion(&turn.session));
                    return;
                }
                Some(Ok(reply))
                    if matches!(decode_prompt_result(reply), Ok(StopReason::EndTurn)) =>
                {
                    if let Some(tasks) = turn.replies.take() {
                        tasks.spawn(async move {
                            if let Some(failure) = turn
                                .inspector
                                .inspect(&turn.session, turn.cursor, &response)
                                .await
                            {
                                self.reject(failure);
                            } else {
                                self.finish_observed(response, local_cause);
                            }
                        });
                        return;
                    }
                }
                _ => {}
            }
        }
        self.finish_observed(response, local_cause);
    }
    /// How the turn ended is still what the agent answered. That its text is missing travels beside
    /// it, and says nothing about the quota: an empty text is no evidence to inspect.
    fn finish_uncaptured(mut self) {
        if let Some(turn) = self.quota.take()
            && let Some(Err(error)) = &self.wire_result
            && super::turn_quota::coded_exhaustion(error)
        {
            self.reject(turn.inspector.coded_exhaustion(&turn.session));
            return;
        }
        self.finish_observed(
            String::new(),
            Some(LocalCause::Other(OUTPUT_NOT_CAPTURED.to_owned())),
        );
    }
    fn finish_observed(self, response: String, local_cause: Option<LocalCause>) {
        if let Some(Err(error)) = &self.wire_result
            && let Some(mut failure) =
                crate::provider_acp_error_mapping::acp_operation_error(error.clone())
                    .coded_wire_failure()
        {
            match self.lost_session {
                Some(LostSession::BeforeThePrompt) => {
                    failure.kind = ProviderWireFailureKind::SessionNotFound;
                }
                Some(LostSession::DuringTheTurn) => {
                    failure.kind = ProviderWireFailureKind::SessionLostDuringTurn;
                }
                None => {}
            }
            self.completion
                .send(WorkReply::Dispatch(DispatchResult::PromptFailed {
                    authorization: self.authorization,
                    failure,
                }));
            return;
        }
        let outcome = match self.wire_result {
            Some(Ok(reply)) => {
                decode_prompt_result(&reply).map_or(WireOutcome::Unknown, |stop_reason| {
                    WireOutcome::Confirmed(PromptCompletion {
                        turn_usage: crate::provider_prompt_result_codec::decode_prompt_usage(
                            &reply,
                        )
                        .map(Box::new),
                        stop_reason,
                        local_cause,
                        response,
                    })
                })
            }
            _ => WireOutcome::Unknown,
        };
        self.completion
            .send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                authorization: self.authorization,
                outcome,
            }));
    }
}

#[derive(Clone)]
pub(crate) struct PromptTerminalSender {
    sender: mpsc::Sender<PromptTerminal>,
    publication: Arc<Mutex<()>>,
    #[cfg(feature = "test-observation")]
    observer: Option<TerminalAdmissionObserver>,
}

pub(crate) struct PromptTerminalReceiver {
    receiver: mpsc::Receiver<PromptTerminal>,
    publication: Arc<Mutex<()>>,
    #[cfg(test)]
    close_waiting: Option<tokio::sync::oneshot::Sender<()>>,
}

pub(super) fn prompt_terminal_channel() -> (PromptTerminalSender, PromptTerminalReceiver) {
    let (sender, receiver) = mpsc::channel(1);
    let publication = Arc::new(Mutex::new(()));
    (
        PromptTerminalSender {
            sender,
            publication: Arc::clone(&publication),
            #[cfg(feature = "test-observation")]
            observer: None,
        },
        PromptTerminalReceiver {
            receiver,
            publication,
            #[cfg(test)]
            close_waiting: None,
        },
    )
}

impl PromptTerminalSender {
    fn send_or_finish(&self, terminal: PromptTerminal) {
        #[cfg(feature = "test-observation")]
        let turn = terminal.turn;
        let result = {
            let _publication = self
                .publication
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.sender.try_send(terminal)
        };
        #[cfg(feature = "test-observation")]
        if let Some(observer) = &self.observer {
            let outcome = match &result {
                Ok(()) => TerminalAdmission::Queued,
                Err(mpsc::error::TrySendError::Closed(_)) => TerminalAdmission::Closed,
                Err(mpsc::error::TrySendError::Full(_)) => TerminalAdmission::Full,
            };
            observer.report(turn, outcome);
        }
        if let Err(undelivered) = result {
            undelivered.into_inner().finish_uncaptured();
        }
    }

    #[cfg(feature = "test-observation")]
    pub(super) fn with_observer(mut self, observer: TerminalAdmissionObserver) -> Self {
        self.observer = Some(observer);
        self
    }
}

impl PromptTerminalReceiver {
    pub(crate) async fn recv(&mut self) -> Option<PromptTerminal> {
        self.receiver.recv().await
    }
}

impl Drop for PromptTerminalReceiver {
    fn drop(&mut self) {
        let pending = {
            // Tokio's try_send reserves capacity and publishes in separate
            // steps. Complete that span before closing and taking leftovers.
            let _publication = lock_for_close(
                &self.publication,
                #[cfg(test)]
                self.close_waiting.take(),
            );
            self.receiver.close();
            let mut pending = Vec::new();
            while let Ok(terminal) = self.receiver.try_recv() {
                pending.push(terminal);
            }
            pending
        };
        drop(pending);
    }
}

fn lock_for_close(
    gate: &Mutex<()>,
    #[cfg(test)] waiting: Option<tokio::sync::oneshot::Sender<()>>,
) -> MutexGuard<'_, ()> {
    #[cfg(test)]
    if let Some(waiting) = waiting {
        match gate.try_lock() {
            Ok(locked) => return locked,
            Err(std::sync::TryLockError::Poisoned(error)) => return error.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                let _test_gone = waiting.send(());
            }
        }
    }
    gate.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(feature = "test-observation")]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum TerminalAdmission {
    Queued,
    Closed,
    Full,
}

#[cfg(feature = "test-observation")]
type TerminalAdmissionSignal = tokio::sync::oneshot::Sender<(TurnId, TerminalAdmission)>;

#[cfg(feature = "test-observation")]
#[derive(Clone, Default)]
pub(super) struct TerminalAdmissionObserver(Arc<Mutex<Option<TerminalAdmissionSignal>>>);

#[cfg(feature = "test-observation")]
impl TerminalAdmissionObserver {
    pub(super) fn observe(&self) -> tokio::sync::oneshot::Receiver<(TurnId, TerminalAdmission)> {
        let (signal, observed) = tokio::sync::oneshot::channel();
        let previous = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(signal);
        assert!(
            previous.is_none(),
            "one pending prompt terminal observation"
        );
        observed
    }

    fn report(&self, turn: TurnId, outcome: TerminalAdmission) {
        let signal = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(signal) = signal {
            let _test_gone = signal.send((turn, outcome));
        }
    }
}

#[cfg(test)]
#[path = "prompt_terminal_test.rs"]
mod tests;
