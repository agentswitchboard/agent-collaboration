//! Force one sealed group and isolate a row that fails the whole transaction.
use super::{
    BUSY_ATTEMPTS, GroupFailure, PoisonError, RecordingBehindReason, SessionLogGroupError,
    SessionLogGroupMember, SessionLogMemberOutcome, SessionLogTrouble, SessionLogWriterTask,
    WriterRequest, answer, fail, reconcile_uncertain,
};

type GroupResult = Result<Vec<Option<SessionLogMemberOutcome>>, GroupFailure>;

impl SessionLogWriterTask {
    pub(super) async fn force_group(&self, group: Vec<WriterRequest>) {
        let result = self.try_force(&group).await;
        if group.len() > 1
            && let Err(GroupFailure::NotSaved(error)) = &result
            && !matches!(
                error.store_error().trouble(),
                SessionLogTrouble::Busy | SessionLogTrouble::Full
            )
        {
            // The transaction rolled back. Preserve requests' ordering and unanswered
            // work while retrying each request with its own header and registration.
            for request in group {
                let result = self.try_force(std::slice::from_ref(&request)).await;
                self.complete_group(vec![request], result);
            }
        } else {
            self.complete_group(group, result);
        }
    }

    async fn try_force(&self, group: &[WriterRequest]) -> GroupResult {
        let writer = &self.writer;
        let started = writer.clock.monotonic_now();
        writer
            .health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .force_started(started);
        let mut members: Vec<SessionLogGroupMember> = Vec::with_capacity(group.len());
        let mut answer_at = Vec::with_capacity(group.len());
        for request in group {
            match request {
                WriterRequest::Events {
                    session,
                    ensure,
                    registration,
                    events,
                    ..
                } => {
                    if let Some(input) = ensure {
                        members.push(SessionLogGroupMember::EnsureSession(input.clone()));
                    }
                    if let Some(binding) = registration {
                        members.push(SessionLogGroupMember::BindRegistration {
                            session_key: session.clone(),
                            binding: binding.clone(),
                        });
                    }
                    answer_at.push(members.len());
                    members.push(SessionLogGroupMember::Events {
                        session_key: session.clone(),
                        events: events.clone(),
                    });
                }
                WriterRequest::Draft { input, .. } => {
                    answer_at.push(members.len());
                    members.push(SessionLogGroupMember::Draft(input.clone()));
                }
            }
        }
        {
            let mut store = writer.store.lock().await;
            let mut attempts = 1;
            let result = loop {
                let result = store.commit_group(&members, writer.now_ms()).await;
                match result {
                    // A busy group rolled back whole; it is retried a bounded number of times
                    // before it is reported (A19). Nothing was numbered or confirmed meanwhile.
                    Err(SessionLogGroupError::NotSaved(ref error))
                        if error.trouble() == SessionLogTrouble::Busy
                            && attempts < BUSY_ATTEMPTS =>
                    {
                        attempts += 1;
                    }
                    result => break result,
                }
            };
            // Saved events reach the live stream before the store is released (M20).
            match result {
                Ok(outcomes) => {
                    let outcomes = answer_at
                        .iter()
                        .map(|index| outcomes.get(*index).cloned())
                        .collect::<Vec<_>>();
                    for session in writer.live.publish_saved(group, &outcomes) {
                        // A failed read keeps its place on the live stream.
                        if let Err(error) = writer.live.resolve_pending(&mut store, &session).await
                        {
                            tracing::warn!(trouble = ?error.trouble(), "session log still cannot confirm earlier live events");
                        }
                    }
                    Ok(outcomes)
                }
                Err(SessionLogGroupError::Uncertain(error)) => {
                    Err(reconcile_uncertain(&mut store, group, error, &writer.live).await)
                }
                Err(error) => Err(GroupFailure::NotSaved(error)),
            }
        }
    }

    fn complete_group(&self, group: Vec<WriterRequest>, result: GroupResult) {
        match result {
            Ok(outcomes) => {
                self.writer.record_health(None, &group, &outcomes);
                for (request, outcome) in group.into_iter().zip(outcomes) {
                    match outcome {
                        Some(outcome) => answer(request, outcome),
                        None => fail(request, RecordingBehindReason::Unavailable),
                    }
                }
            }
            Err(GroupFailure::NotSaved(error)) => {
                let reason = RecordingBehindReason::from(error.store_error().trouble());
                self.writer.record_health(Some(reason), &group, &[]);
                for request in group {
                    fail(request, reason);
                }
            }
            Err(GroupFailure::Reconciled { trouble, landed }) => {
                let reason = RecordingBehindReason::from(trouble);
                self.writer.record_health(Some(reason), &group, &landed);
                for (request, outcome) in group.into_iter().zip(landed) {
                    match outcome {
                        Some(outcome) => answer(request, outcome),
                        None => fail(request, reason),
                    }
                }
            }
        }
    }
}
