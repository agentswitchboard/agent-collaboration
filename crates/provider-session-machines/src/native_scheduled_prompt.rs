//! Decisions for one native scheduled attempt. Only the runtime owns time and connections.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeEntryMode {
    HeldUnmaterialized,
    PersistedOrLive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeStartRefusal {
    SessionGone,
    SessionBusy,
    InternalFault,
    SessionBlocked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeRunFailureKind {
    TurnStopped,
    SessionEnded,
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
    ServerCallback,
    ServerRequestResolved,
    TurnCompleted(NativeTurnStatus),
    Unrelated,
    ConnectionLostOrRetired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ObservationDecision {
    Ignore,
    HandleCallback,
    WithdrawRequest,
    Finish,
    Fail(NativeRunFailureKind),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Reading,
    Resuming,
    Ready,
    Submitting,
    Observing,
    RefusedBeforeSubmission,
    EndedAfterSubmission,
}

pub struct NativeScheduleRunMachine {
    phase: Phase,
    entry: NativeEntryMode,
}

impl NativeScheduleRunMachine {
    pub fn new(entry: NativeEntryMode) -> Self {
        let phase = match entry {
            NativeEntryMode::HeldUnmaterialized => Phase::Ready,
            NativeEntryMode::PersistedOrLive => Phase::Reading,
        };
        Self { phase, entry }
    }

    pub fn submission_started(&self) -> bool {
        matches!(
            self.phase,
            Phase::Submitting | Phase::Observing | Phase::EndedAfterSubmission
        )
    }

    pub fn on_read_thread(
        &mut self,
        read: NativeReadObservation,
    ) -> Result<(), NativeStartRefusal> {
        use NativeReadObservation as Read;
        if self.phase != Phase::Reading {
            return Err(NativeStartRefusal::InternalFault);
        }
        self.phase = Phase::RefusedBeforeSubmission;
        match read {
            Read::Idle | Read::NotLoaded | Read::MissingNotLoaded => {}
            Read::Rejected => return Err(NativeStartRefusal::SessionGone),
            Read::Active => return Err(NativeStartRefusal::SessionBusy),
            Read::Other | Read::InvalidResponse | Read::TransportUnavailable => {
                return Err(NativeStartRefusal::InternalFault);
            }
        };
        self.phase = Phase::Resuming;
        Ok(())
    }

    pub fn on_resume_thread(
        &mut self,
        resume: NativeResumeObservation,
    ) -> Result<(), NativeStartRefusal> {
        use NativeResumeObservation as Resume;
        let Phase::Resuming = self.phase else {
            return Err(NativeStartRefusal::InternalFault);
        };
        self.phase = Phase::RefusedBeforeSubmission;
        match resume {
            Resume::IdleNoInProgressTurn => self.phase = Phase::Ready,
            Resume::NotLoaded | Resume::Rejected => return Err(NativeStartRefusal::SessionGone),
            Resume::ActiveOrInProgressTurn => return Err(NativeStartRefusal::SessionBusy),
            Resume::OtherOrInvalid | Resume::TransportUnavailable => {
                return Err(NativeStartRefusal::InternalFault);
            }
        }
        Ok(())
    }

    pub fn on_begin_submission(&mut self) -> bool {
        let Phase::Ready = self.phase else {
            return false;
        };
        self.phase = Phase::Submitting;
        true
    }

    pub fn on_start_turn(
        &mut self,
        start: NativeStartTurnObservation,
    ) -> Option<StartTurnDecision> {
        use HeldBindingDisposition::{Finish, Restore};
        use NativeReadObservation as Read;
        use NativeStartRefusal::{InternalFault, SessionBusy, SessionGone};
        use NativeStartTurnObservation as Start;
        let Phase::Submitting = self.phase else {
            return None;
        };
        self.phase = Phase::EndedAfterSubmission;
        let (reason, held) = match start {
            Start::Accepted => {
                self.phase = Phase::Observing;
                return Some(StartTurnDecision::TurnAccepted);
            }
            Start::AcceptedMissingTurnId | Start::AmbiguousOrTimeout => {
                return Some(StartTurnDecision::AmbiguousAfterDispatch);
            }
            Start::InvalidInput => (InternalFault, Restore),
            Start::Unavailable => (InternalFault, Finish),
            Start::Rejected { follow_up_read } => {
                let reason = match follow_up_read {
                    Some(Read::MissingNotLoaded | Read::NotLoaded | Read::Rejected) => SessionGone,
                    Some(Read::Active) => SessionBusy,
                    _ => InternalFault,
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
        let Phase::Observing = self.phase else {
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
            Event::ServerCallback => return Decision::HandleCallback,
            Event::ServerRequestResolved => return Decision::WithdrawRequest,
        };
        self.phase = Phase::EndedAfterSubmission;
        terminal
    }
}

#[cfg(test)]
#[path = "native_scheduled_prompt_test.rs"]
mod tests;
