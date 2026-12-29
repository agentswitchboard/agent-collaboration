//! One save as the writer queues it, and the answer it owes the caller.

use router_clock::ClockInstant;
use switchboard_session_log::{
    DraftRowInput, DraftSaved, NewSessionLogEvent, SessionLogKey, SessionLogMemberOutcome,
    SessionLogSessionInput, SessionRegistrationBinding,
};
use tokio::sync::oneshot;

use super::{DraftSaveFailure, LiveTextStep, SessionLogCommitFailure, SessionLogCommitted};
use crate::recording_health::RecordingBehindReason;

pub(super) enum WriterRequest {
    Events {
        session: SessionLogKey,
        /// Gives the session its log in the same group if it has none.
        ensure: Option<SessionLogSessionInput>,
        /// Central's registration, recorded on the header in the same group.
        registration: Option<SessionRegistrationBinding>,
        events: Vec<NewSessionLogEvent>,
        queued_at: ClockInstant,
        /// Additional reserved timestamps coalesced into this single save request (R48).
        extra_queued_at: Vec<ClockInstant>,
        /// Live text steps paired with their causal event-count boundary (`0` before `events[0]`,
        /// `k` immediately after `events[k - 1]`), delivered inside `publish_saved` ONLY on commit.
        live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
        reply: oneshot::Sender<Result<SessionLogCommitted, SessionLogCommitFailure>>,
    },
    Draft {
        input: DraftRowInput,
        queued_at: ClockInstant,
        reply: oneshot::Sender<Result<DraftSaved, DraftSaveFailure>>,
    },
}

impl WriterRequest {
    pub(super) fn session(&self) -> &SessionLogKey {
        match self {
            Self::Events { session, .. } => session,
            Self::Draft { input, .. } => &input.session_key,
        }
    }

    pub(super) fn queued_at(&self) -> ClockInstant {
        match self {
            Self::Events { queued_at, .. } | Self::Draft { queued_at, .. } => *queued_at,
        }
    }

    pub(super) fn extra_queued_at(&self) -> &[ClockInstant] {
        match self {
            Self::Events {
                extra_queued_at, ..
            } => extra_queued_at,
            Self::Draft { .. } => &[],
        }
    }
}

pub(super) type EventsReceipt =
    oneshot::Receiver<Result<SessionLogCommitted, SessionLogCommitFailure>>;

/// A request to save `events`, and the receiver of its answer.
pub(super) fn events_request(
    session: SessionLogKey,
    ensure: Option<SessionLogSessionInput>,
    registration: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    queued_at: ClockInstant,
) -> (WriterRequest, EventsReceipt) {
    coalesced_events_request(
        session,
        ensure,
        registration,
        events,
        queued_at,
        Vec::new(),
        Vec::new(),
    )
}

/// A coalesced request carrying `events`, every reserved timestamp, and causal live-text steps.
pub(super) fn coalesced_events_request(
    session: SessionLogKey,
    ensure: Option<SessionLogSessionInput>,
    registration: Option<SessionRegistrationBinding>,
    events: Vec<NewSessionLogEvent>,
    queued_at: ClockInstant,
    extra_queued_at: Vec<ClockInstant>,
    live_at_event_count: Vec<(usize, Vec<LiveTextStep>)>,
) -> (WriterRequest, EventsReceipt) {
    let (reply, receiver) = oneshot::channel();
    let request = WriterRequest::Events {
        session,
        ensure,
        registration,
        events,
        queued_at,
        extra_queued_at,
        live_at_event_count,
        reply,
    };
    (request, receiver)
}

pub(super) fn answer(request: WriterRequest, outcome: SessionLogMemberOutcome) {
    match (request, outcome) {
        (
            WriterRequest::Events { reply, .. },
            SessionLogMemberOutcome::EventsSaved { history_id, events },
        ) => {
            let _caller_gone = reply.send(Ok(SessionLogCommitted { history_id, events }));
        }
        (WriterRequest::Events { reply, .. }, SessionLogMemberOutcome::EventsRefused(refusal)) => {
            let _caller_gone = reply.send(Err(SessionLogCommitFailure::Refused(refusal)));
        }
        (WriterRequest::Draft { reply, .. }, SessionLogMemberOutcome::DraftSaved(saved)) => {
            let _caller_gone = reply.send(Ok(saved));
        }
        (WriterRequest::Draft { reply, .. }, SessionLogMemberOutcome::DraftRefused(refusal)) => {
            let _caller_gone = reply.send(Err(DraftSaveFailure::Refused(refusal)));
        }
        (request, _mismatched) => fail(request, RecordingBehindReason::Unavailable),
    }
}

pub(super) fn fail(request: WriterRequest, reason: RecordingBehindReason) {
    match request {
        WriterRequest::Events { reply, .. } => {
            let _caller_gone = reply.send(Err(SessionLogCommitFailure::NotSaved(reason)));
        }
        WriterRequest::Draft { reply, .. } => {
            let _caller_gone = reply.send(Err(DraftSaveFailure::NotSaved(reason)));
        }
    }
}
