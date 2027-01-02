//! Custody calls into this table synchronously. It never takes the turn admission lock.
use super::TurnKey;
use crate::GuardianApprovalCommand;
use crate::native_answer_table::AnswerEncoder;
use approval_request_protocol::{HolderEnding, OfferedOptionId};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use switchboard_approval_ports::{
    ApprovalHarnessPort, HarnessApprovalValues, LocalSessionBindingId, ProviderAskEnding,
    ReplyHandoverKind, ReplyKind, ReplySubmissionKind, ReplySubmissionOutcome,
    StartedReplySubmission, UnstartedWaitRelease, WaitBindingRevocation, WaitReleaseKind,
    WaitReleaseOutcome, WaitingRequestId,
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum RequestId {
    Number(i64),
    Text(String),
}

impl RequestId {
    pub(super) fn parse(id: &Value) -> Option<Self> {
        if let Some(number) = id.as_i64() {
            Some(Self::Number(number))
        } else {
            id.as_str().map(|text| Self::Text(text.to_owned()))
        }
    }

    fn into_json(self) -> Value {
        match self {
            Self::Number(number) => json!(number),
            Self::Text(text) => Value::String(text),
        }
    }
}

pub struct NativeReply {
    pub id: Value,
    pub result: Result<Value, &'static str>,
}

impl NativeReply {
    pub async fn write(
        self,
        connection: &mut codex_native_integration::NativeProtocolConnection,
    ) -> Result<(), codex_native_integration::NativeConnectionError> {
        match self.result {
            Ok(value) => connection.submit_callback_response(self.id, value).await,
            Err(message) => connection.submit_callback_error(self.id, message).await,
        }
    }
}

fn unanswered(reply: &ReplyKind) -> &'static str {
    use switchboard_approval_ports::LocalApprovalRefusal as Refusal;
    match reply {
        ReplyKind::LocalRefusal(reason) => match reason {
            Refusal::UnregisteredSessionBinding => "Approval session binding is unavailable",
            Refusal::UnknownCentralSession => "Approval session is not registered",
            Refusal::WaitStopped(_) => "Approval wait stopped",
            Refusal::WaitNotSaved => "Approval wait could not be saved",
            Refusal::RaiseRefused(_) => "Central refused the approval request",
        },
        ReplyKind::CentralEnding(
            ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::TimedOut {},
            }
            | ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::TimedOut {},
            },
        ) => "Approval request timed out",
        ReplyKind::CentralEnding(
            ProviderAskEnding::ProviderApproval {
                ending: HolderEnding::Cancelled { .. },
            }
            | ProviderAskEnding::ProviderQuestion {
                ending: HolderEnding::Cancelled { .. },
            },
        ) => "Approval request ended without an answer",
        ReplyKind::CentralEnding(_) => "Approval answer does not match the request",
    }
}

pub(super) struct ReplySlot {
    pub turn: TurnKey,
    pub target: ReplyTarget,
    pub revoked: bool,
}

pub(super) enum ReplyTarget {
    Callback {
        id: RequestId,
        digest: [u8; 64],
        encode: AnswerEncoder,
        log: Box<crate::NativeRefusalLog>,
        sender: UnboundedSender<NativeReply>,
    },
    GuardianAction {
        command: Box<GuardianApprovalCommand>,
        allow_option_id: OfferedOptionId,
        decline_option_id: OfferedOptionId,
        dispatcher: UnboundedSender<GuardianApprovalCommand>,
    },
}

impl ReplyTarget {
    fn submit(self, reply: ReplyKind) -> ReplyHandoverKind {
        match self {
            Self::Callback {
                id,
                digest: _,
                encode,
                log,
                sender,
            } => {
                let failure = unanswered(&reply);
                let result = encode(reply).ok_or(failure);
                let id = id.into_json();
                if let Err(reason) = &result {
                    log.warn_before_reply(&id, reason, false);
                }
                if sender.send(NativeReply { id, result }).is_err() {
                    return ReplyHandoverKind::NotHandedOver;
                }
            }
            Self::GuardianAction {
                command,
                allow_option_id,
                decline_option_id,
                dispatcher,
            } => {
                let outcome = match reply {
                    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                        ending: HolderEnding::Decided { answer, .. },
                    }) if answer == allow_option_id => {
                        if let Err(error) = dispatcher.send(*command) {
                            tracing::warn!(thread_id=%error.0.thread_id,review_id=%error.0.review_id,"Guardian dispatcher closed");
                            return ReplyHandoverKind::NotHandedOver;
                        }
                        return ReplyHandoverKind::HandedToConnection;
                    }
                    ReplyKind::CentralEnding(ProviderAskEnding::ProviderApproval {
                        ending: HolderEnding::Decided { answer, .. },
                    }) if answer == decline_option_id => "declined",
                    other => unanswered(&other),
                };
                tracing::info!(thread_id=%command.thread_id,review_id=%command.review_id,outcome,"Guardian action remains denied");
            }
        }
        ReplyHandoverKind::HandedToConnection
    }
}

pub struct CodexApprovalHarness {
    pub(super) values: Arc<HarnessApprovalValues>,
    slots: Mutex<HashMap<WaitingRequestId, ReplySlot>>,
    bindings: Mutex<HashMap<String, LocalSessionBindingId>>,
}

impl CodexApprovalHarness {
    pub fn new(values: Arc<HarnessApprovalValues>) -> Self {
        Self {
            values,
            slots: Mutex::default(),
            bindings: Mutex::default(),
        }
    }

    pub(super) fn slots(&self) -> MutexGuard<'_, HashMap<WaitingRequestId, ReplySlot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn owns_wait(&self, wait: &WaitingRequestId) -> bool {
        self.slots().contains_key(wait)
    }

    pub fn register_binding(&self, thread: String, binding: LocalSessionBindingId) {
        self.bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread, binding);
    }

    pub fn retire_binding(&self, thread: &str, binding: &LocalSessionBindingId) {
        let mut bindings = self.bindings.lock().unwrap_or_else(PoisonError::into_inner);
        if bindings.get(thread) == Some(binding) {
            bindings.remove(thread);
        }
    }

    pub(super) fn binding(&self, thread: &str) -> Option<LocalSessionBindingId> {
        self.bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(thread)
            .cloned()
    }
}

impl ApprovalHarnessPort for CodexApprovalHarness {
    fn submit_started_reply(&self, submission: StartedReplySubmission) -> ReplySubmissionOutcome {
        let (wait, reply) = submission.into_parts();
        let mut slots = self.slots();
        let slot = match slots.entry(wait) {
            Entry::Occupied(entry) if !entry.get().revoked => entry.remove(),
            _ => {
                return self
                    .values
                    .reply_submission_outcome(ReplySubmissionKind::SlotGoneBeforeSubmission);
            }
        };
        // Publish before a concurrent stop can observe that the slot is gone.
        let handover = slot.target.submit(reply.into_kind());
        drop(slots);
        self.values
            .reply_submission_outcome(ReplySubmissionKind::Handover(handover))
    }

    fn revoke_wait_binding(&self, revocation: WaitBindingRevocation) {
        if let Some(slot) = self.slots().get_mut(revocation.waiting_request()) {
            slot.revoked = true;
        }
    }

    fn release_unstarted_wait(&self, release: UnstartedWaitRelease) -> WaitReleaseOutcome {
        let outcome = if self.slots().remove(release.waiting_request()).is_some() {
            WaitReleaseKind::ReleasedWithoutReply
        } else {
            WaitReleaseKind::AlreadyGone
        };
        self.values.wait_release_outcome(outcome)
    }
}
