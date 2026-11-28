//! A scripted stand-in for the link behind every Central-backed tool.
use std::{
    collections::VecDeque,
    future::ready,
    sync::{Mutex, PoisonError},
};

use collaboration_protocol::central_tool_port::{
    AdmittedLocalSession, CentralPendingPostsFuture, CentralStatusFuture, CentralSubmission,
    CentralToolFuture, CentralToolPayload, CentralToolPort, RequestId, RequestScope,
};
use collaboration_protocol::link_tool_result::LinkRefusal;
use collaboration_protocol::message_tools::SessionRef;
use collaboration_protocol::outgoing_write_tools::{PendingThreadPost, RequestStatus};

/// One scripted answer of the port: what the link reports, or how it refused.
pub type ScriptedCentralOutcome = Result<CentralSubmission, LinkRefusal>;

/// One scripted status read: the status, or how the port refused.
pub type ScriptedStatusOutcome = Result<RequestStatus, LinkRefusal>;

/// One scripted pending-posts read: the caller's posts, or how the port refused.
pub type ScriptedPendingOutcome = Result<Vec<PendingThreadPost>, LinkRefusal>;

/// One pending-posts read the port received, and how many submissions came before it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedPendingRead {
    pub caller: SessionRef,
    pub after_submissions: usize,
}

/// One status read the port received.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordedStatusRead {
    pub caller: SessionRef,
    pub request_id: RequestId,
    pub scope: RequestScope,
}

/// Records each submission with its admitted caller and replays scripted outcomes in order.
#[derive(Default)]
pub struct FakeCentralToolPort {
    /// The readiness refusal this port reports; `None` means the link takes requests.
    not_ready: Option<LinkRefusal>,
    submitted: Mutex<Vec<(SessionRef, CentralToolPayload)>>,
    outcomes: Mutex<VecDeque<ScriptedCentralOutcome>>,
    status_reads: Mutex<Vec<RecordedStatusRead>>,
    statuses: Mutex<VecDeque<ScriptedStatusOutcome>>,
    pending_reads: Mutex<Vec<RecordedPendingRead>>,
    /// Scripted pending reads; once they run out, the outbox holds no posts.
    pending: Mutex<VecDeque<ScriptedPendingOutcome>>,
}

impl FakeCentralToolPort {
    pub fn answering(outcomes: impl IntoIterator<Item = ScriptedCentralOutcome>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into_iter().collect()),
            ..Self::default()
        }
    }

    /// Scripts the status reads, answered in order.
    #[must_use]
    pub fn with_statuses(self, statuses: impl IntoIterator<Item = ScriptedStatusOutcome>) -> Self {
        Self {
            statuses: Mutex::new(statuses.into_iter().collect()),
            ..self
        }
    }

    /// Scripts the pending-posts reads, answered in order.
    #[must_use]
    pub fn with_pending_posts(
        self,
        pending: impl IntoIterator<Item = ScriptedPendingOutcome>,
    ) -> Self {
        Self {
            pending: Mutex::new(pending.into_iter().collect()),
            ..self
        }
    }

    /// A port whose link is not ready: `check_available` reports `refusal`.
    pub fn not_ready(refusal: LinkRefusal) -> Self {
        Self {
            not_ready: Some(refusal),
            ..Self::default()
        }
    }

    /// Every submission so far, oldest first.
    pub fn submitted(&self) -> Vec<(SessionRef, CentralToolPayload)> {
        self.submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every status read so far, oldest first.
    pub fn status_reads(&self) -> Vec<RecordedStatusRead> {
        self.status_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every pending-posts read so far, oldest first.
    pub fn pending_reads(&self) -> Vec<RecordedPendingRead> {
        self.pending_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The scripted outcomes no submission has used yet.
    pub fn unused_outcomes(&self) -> usize {
        self.outcomes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

impl CentralToolPort for FakeCentralToolPort {
    fn check_available(&self) -> Result<(), LinkRefusal> {
        self.not_ready.clone().map_or(Ok(()), Err)
    }

    #[expect(
        clippy::panic,
        reason = "a test must script an outcome for every submission it causes"
    )]
    fn submit<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        payload: CentralToolPayload,
    ) -> CentralToolFuture<'call> {
        self.submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((caller.address().clone(), payload));
        let outcome = self
            .outcomes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        let Some(outcome) = outcome else {
            panic!("FakeCentralToolPort received a submission with no scripted outcome");
        };
        Box::pin(ready(outcome))
    }

    #[expect(
        clippy::panic,
        reason = "a test must script a status for every status read it causes"
    )]
    fn request_status<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: RequestId,
        scope: RequestScope,
    ) -> CentralStatusFuture<'call> {
        self.status_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(RecordedStatusRead {
                caller: caller.address().clone(),
                request_id,
                scope,
            });
        let status = self
            .statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        let Some(status) = status else {
            panic!("FakeCentralToolPort received a status read with no scripted status");
        };
        Box::pin(ready(status))
    }

    fn pending_thread_posts<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
    ) -> CentralPendingPostsFuture<'call> {
        let after_submissions = self
            .submitted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len();
        self.pending_reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(RecordedPendingRead {
                caller: caller.address().clone(),
                after_submissions,
            });
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()));
        Box::pin(ready(pending))
    }
}
