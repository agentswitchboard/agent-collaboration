//! Decisions for one native scheduled attempt. Only the runtime owns time and connections.
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeEntryMode {
    HeldUnmaterialized,
    PersistedOrLive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeThreadOwnership {
    /// Idle can outlive a previous connection. An attending client gets time to answer.
    LoadedAtRead,
    RouterOpened,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeStartRefusal {
    SessionGone,
    SessionBusy,
    SessionBlocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeRunFailureKind {
    TurnStopped,
    SessionEnded,
    ApprovalUnavailable,
    ApprovalUnanswered,
    ProtocolViolation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HeldBindingDisposition {
    None,
    Restore,
    Finish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeReadObservation {
    Idle,
    NotLoaded,
    MissingNotLoaded,
    Active,
    Rejected,
    Other,
    InvalidResponse,
    TransportUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeResumeObservation {
    IdleNoInProgressTurn,
    ActiveOrInProgressTurn,
    OtherOrInvalid,
    TransportUnavailable,
    NotLoaded,
    Rejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeStartTurnObservation {
    Accepted,
    AcceptedMissingTurnId,
    AmbiguousOrTimeout,
    InvalidInput,
    Unavailable,
    Rejected {
        follow_up_read: Option<NativeReadObservation>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartTurnDecision {
    TurnAccepted,
    AmbiguousAfterDispatch,
    DefinitivelyUnsent {
        reason: NativeStartRefusal,
        held: HeldBindingDisposition,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeTurnStatus {
    Completed,
    Interrupted,
    Failed,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NativeObservationEvent {
    InvalidServerMessage,
    ServerCallback {
        request_key: String,
        matched_turn: bool,
    },
    ServerRequestResolved(String),
    ApprovalGraceElapsed(String),
    TurnCompleted(NativeTurnStatus),
    Unrelated,
    ConnectionLostOrRetired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObservationDecision {
    Ignore,
    StartApprovalGrace(String),
    ClearApprovalGrace(String),
    RefuseCallbackAndFail {
        request_key: String,
        interrupt_turn: bool,
        kind: NativeRunFailureKind,
    },
    Finish,
    Fail(NativeRunFailureKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Reading,
    Resuming(NativeThreadOwnership),
    Ready(NativeThreadOwnership),
    Submitting(NativeThreadOwnership),
    Observing(NativeThreadOwnership),
    RefusedBeforeSubmission,
    EndedAfterSubmission,
}

pub struct NativeScheduleRunMachine {
    phase: Phase,
    entry: NativeEntryMode,
    pending: BTreeMap<String, bool>,
}

impl NativeScheduleRunMachine {
    pub fn new(entry: NativeEntryMode) -> Self {
        let phase = match entry {
            NativeEntryMode::HeldUnmaterialized => {
                Phase::Ready(NativeThreadOwnership::RouterOpened)
            }
            NativeEntryMode::PersistedOrLive => Phase::Reading,
        };
        Self {
            phase,
            entry,
            pending: BTreeMap::new(),
        }
    }

    pub fn submission_started(&self) -> bool {
        matches!(
            self.phase,
            Phase::Submitting(_) | Phase::Observing(_) | Phase::EndedAfterSubmission
        )
    }

    pub fn on_read_thread(
        &mut self,
        read: NativeReadObservation,
    ) -> Result<(), NativeStartRefusal> {
        use NativeReadObservation as Read;
        if self.phase != Phase::Reading {
            return Err(NativeStartRefusal::SessionBusy);
        }
        self.phase = Phase::RefusedBeforeSubmission;
        let ownership = match read {
            Read::Idle => NativeThreadOwnership::LoadedAtRead,
            Read::NotLoaded | Read::MissingNotLoaded => NativeThreadOwnership::RouterOpened,
            Read::Rejected => return Err(NativeStartRefusal::SessionGone),
            Read::Active | Read::Other | Read::InvalidResponse | Read::TransportUnavailable => {
                return Err(NativeStartRefusal::SessionBusy);
            }
        };
        self.phase = Phase::Resuming(ownership);
        Ok(())
    }

    pub fn on_resume_thread(
        &mut self,
        resume: NativeResumeObservation,
    ) -> Result<(), NativeStartRefusal> {
        use NativeResumeObservation as Resume;
        let Phase::Resuming(ownership) = self.phase else {
            return Err(NativeStartRefusal::SessionBusy);
        };
        self.phase = Phase::RefusedBeforeSubmission;
        match resume {
            Resume::IdleNoInProgressTurn => self.phase = Phase::Ready(ownership),
            Resume::NotLoaded | Resume::Rejected => return Err(NativeStartRefusal::SessionGone),
            Resume::ActiveOrInProgressTurn
            | Resume::OtherOrInvalid
            | Resume::TransportUnavailable => return Err(NativeStartRefusal::SessionBusy),
        }
        Ok(())
    }

    pub fn on_begin_submission(&mut self) -> bool {
        let Phase::Ready(ownership) = self.phase else {
            return false;
        };
        self.phase = Phase::Submitting(ownership);
        true
    }

    pub fn on_start_turn(
        &mut self,
        start: NativeStartTurnObservation,
    ) -> Option<StartTurnDecision> {
        use HeldBindingDisposition::{Finish, Restore};
        use NativeReadObservation as Read;
        use NativeStartRefusal::{SessionBusy, SessionGone};
        use NativeStartTurnObservation as Start;
        let Phase::Submitting(ownership) = self.phase else {
            return None;
        };
        self.phase = Phase::EndedAfterSubmission;
        let (reason, held) = match start {
            Start::Accepted => {
                self.phase = Phase::Observing(ownership);
                return Some(StartTurnDecision::TurnAccepted);
            }
            Start::AcceptedMissingTurnId | Start::AmbiguousOrTimeout => {
                return Some(StartTurnDecision::AmbiguousAfterDispatch);
            }
            Start::InvalidInput => (SessionBusy, Restore),
            Start::Unavailable => (SessionBusy, Finish),
            Start::Rejected { follow_up_read } => {
                let reason = match follow_up_read {
                    Some(Read::MissingNotLoaded | Read::NotLoaded | Read::Rejected) => SessionGone,
                    _ => SessionBusy,
                };
                // A failed or cancelled follow-up can itself retire the connection.
                let disposition = match follow_up_read {
                    Some(Read::TransportUnavailable) => Finish,
                    _ => Restore,
                };
                (reason, disposition)
            }
        };
        Some(StartTurnDecision::DefinitivelyUnsent {
            reason,
            held: match self.entry {
                NativeEntryMode::HeldUnmaterialized => held,
                NativeEntryMode::PersistedOrLive => HeldBindingDisposition::None,
            },
        })
    }

    /// The protocol boundary supplies only callbacks and notifications for this run.
    pub fn observe(&mut self, event: NativeObservationEvent) -> ObservationDecision {
        use NativeObservationEvent as Event;
        use NativeRunFailureKind as Failure;
        use ObservationDecision as Decision;
        let Phase::Observing(ownership) = self.phase else {
            return Decision::Ignore;
        };
        let terminal = match event {
            Event::Unrelated => return Decision::Ignore,
            Event::InvalidServerMessage => Decision::Fail(Failure::ProtocolViolation),
            Event::ConnectionLostOrRetired => Decision::Fail(Failure::SessionEnded),
            Event::TurnCompleted(NativeTurnStatus::Completed) => Decision::Finish,
            Event::TurnCompleted(
                NativeTurnStatus::Interrupted | NativeTurnStatus::Failed | NativeTurnStatus::Other,
            ) => Decision::Fail(Failure::TurnStopped),
            Event::ServerCallback {
                request_key,
                matched_turn,
            } => match ownership {
                NativeThreadOwnership::RouterOpened => Decision::RefuseCallbackAndFail {
                    request_key,
                    interrupt_turn: matched_turn,
                    kind: Failure::ApprovalUnavailable,
                },
                NativeThreadOwnership::LoadedAtRead => {
                    if self.pending.contains_key(&request_key) {
                        return Decision::Ignore;
                    }
                    self.pending.insert(request_key.clone(), matched_turn);
                    return Decision::StartApprovalGrace(request_key);
                }
            },
            Event::ServerRequestResolved(key) => {
                return if self.pending.remove(&key).is_some() {
                    Decision::ClearApprovalGrace(key)
                } else {
                    Decision::Ignore
                };
            }
            Event::ApprovalGraceElapsed(request_key) => {
                let Some(interrupt_turn) = self.pending.remove(&request_key) else {
                    return Decision::Ignore;
                };
                Decision::RefuseCallbackAndFail {
                    request_key,
                    interrupt_turn,
                    kind: Failure::ApprovalUnanswered,
                }
            }
        };
        self.pending.clear();
        self.phase = Phase::EndedAfterSubmission;
        terminal
    }
}

#[cfg(test)]
#[path = "native_scheduled_prompt_test.rs"]
mod tests;
