//! A commit whose answer was lost is matched by its exact event ids before anyone is answered
//! (R48).

use switchboard_session_log::{
    NewSessionLogEvent, SavedSessionLogEvent, SessionLogGroupError, SessionLogKey,
    SessionLogMemberOutcome, SessionLogStore, SessionLogStoreError, SessionLogTrouble,
};

use super::{
    SessionLogCommitted, SessionLogReadError, SessionLogWriter, WriterRequest, session_log_live,
};

pub(super) enum GroupFailure {
    NotSaved(SessionLogGroupError),
    /// The commit was uncertain; each events member that is found saved by its exact ids is
    /// answered as saved, and every other member is answered not saved.
    Reconciled {
        trouble: SessionLogTrouble,
        landed: Vec<Option<SessionLogMemberOutcome>>,
    },
}

pub(super) async fn reconcile_uncertain(
    store: &mut SessionLogStore,
    group: &[WriterRequest],
    error: SessionLogStoreError,
    live: &session_log_live::SessionLogLive,
) -> GroupFailure {
    let trouble = error.trouble();
    let mut landed = Vec::with_capacity(group.len());
    for request in group {
        let WriterRequest::Events { events, .. } = request else {
            // A draft is never confirmed on an uncertain force; the next tick saves it again.
            landed.push(None);
            continue;
        };
        let lookup = find_commit(store, events).await;
        landed.push(live.reconcile_events(request, lookup));
    }
    GroupFailure::Reconciled { trouble, landed }
}

/// A save uses a single transaction, so a receipt requires the complete, ordered sequence.
pub(super) async fn find_commit(
    store: &mut SessionLogStore,
    events: &[NewSessionLogEvent],
) -> Result<Option<SessionLogCommitted>, SessionLogStoreError> {
    let mut saved = Vec::with_capacity(events.len());
    let mut history = None;
    let mut previous: Option<u64> = None;
    for event in events {
        let Some((history_id, event_number)) = store.find_event(&event.event_id).await? else {
            return Ok(None);
        };
        if history.as_ref().is_some_and(|id| id != &history_id)
            || previous.is_some_and(|number| number.checked_add(1) != Some(event_number))
        {
            return Err(SessionLogStoreError::InvalidRow(
                "inconsistent event receipt",
            ));
        }
        previous = Some(event_number);
        history = Some(history_id);
        saved.push(SavedSessionLogEvent {
            event_id: event.event_id.clone(),
            event_number,
        });
    }
    Ok(history.map(|history_id| SessionLogCommitted {
        history_id,
        events: saved,
    }))
}

impl SessionLogWriter {
    /// Look up a retry by its original event ids. Unknown outcomes also owe
    /// live readers their events, in the same order as their durable numbers.
    pub(crate) async fn lookup_commit(
        &self,
        session: &SessionLogKey,
        events: &[NewSessionLogEvent],
    ) -> Result<Option<SessionLogCommitted>, SessionLogReadError> {
        self.check_ready()?;
        let mut store = self.store.lock().await;
        self.live.resolve_pending(&mut store, session).await?;
        Ok(find_commit(&mut store, events).await?)
    }
}
