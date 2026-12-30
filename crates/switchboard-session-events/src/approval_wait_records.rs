//! The log's record of the approval waits a session saw open and close (R49).

use std::sync::{Arc, PoisonError};

use switchboard_session_log::{
    NewSessionLogEvent, SessionLogEventContext, SessionLogEventId, SessionLogEventPayload,
    SessionLogKey, SessionLogSessionInput,
};

use super::{SessionLogCommitFailure, SessionLogWriter, ToolWaitSource};
use crate::recording_health::RecordingBehindReason;

/// What an approval wait's open and close records name (R49): our private reference, its turn
/// and its item. Never the offer, the answer, a callback, a secret or who may answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalWaitRecord {
    pub private_ref: String,
    pub turn_id: Option<switchboard_session_payloads::TurnId>,
    pub item_id: Option<switchboard_session_payloads::ItemId>,
}

impl SessionLogWriter {
    pub(crate) fn register_tool_waits(&self, key: &SessionLogKey, source: Arc<dyn ToolWaitSource>) {
        self.tool_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone(), Arc::downgrade(&source));
    }

    pub(super) fn tool_wait_source(&self, key: &SessionLogKey) -> Option<Arc<dyn ToolWaitSource>> {
        self.tool_waits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .and_then(std::sync::Weak::upgrade)
    }

    /// Forces the log's record that an approval wait opened (R49): our private reference, its
    /// turn and the Router run, nothing else. Answers with the saved event's id only after
    /// the forced commit; an uncertain commit is matched by its exact event first.
    pub async fn force_wait_open(
        &self,
        session: SessionLogSessionInput,
        wait: ApprovalWaitRecord,
        router_run: String,
    ) -> Result<SessionLogEventId, SessionLogCommitFailure> {
        let event = NewSessionLogEvent {
            event_id: self.mint_event_id(),
            request_id: String::new(),
            payload: SessionLogEventPayload::ApprovalWaitOpened {
                private_ref: wait.private_ref,
                turn_id: wait.turn_id,
                item_id: wait.item_id,
            },
            context: SessionLogEventContext {
                router_run_id: Some(router_run),
                ..SessionLogEventContext::default()
            },
        };
        let event_id = event.event_id.clone();
        match self.tool_wait_source(&session.session_key) {
            Some(source) => source.submit_wait(self, session, event).await?,
            None => {
                self.commit_events(session.session_key.clone(), Some(session), vec![event])
                    .await?;
            }
        }
        Ok(event_id)
    }

    /// Records that a wait closed on this Mac, naming the same turn and item as its open; the
    /// log refuses a close that names others. Nothing saved is rewritten (R49).
    pub async fn record_wait_closed(
        &self,
        wait: ApprovalWaitRecord,
    ) -> Result<Option<SessionLogKey>, SessionLogCommitFailure> {
        self.check_ready()
            .map_err(|_| SessionLogCommitFailure::NotSaved(RecordingBehindReason::Recovering))?;
        let session = self
            .store
            .lock()
            .await
            .wait_session(&wait.private_ref)
            .await
            .map_err(|error| SessionLogCommitFailure::NotSaved(error.trouble().into()))?;
        let Some(session) = session else {
            return Ok(None);
        };
        let event = self.new_event(SessionLogEventPayload::ApprovalWaitClosed {
            private_ref: wait.private_ref,
            turn_id: wait.turn_id,
            item_id: wait.item_id,
            local_state: switchboard_session_log::WaitCloseState::Closed,
        });
        match self.commit_events(session.clone(), None, vec![event]).await {
            Ok(_)
            | Err(SessionLogCommitFailure::Refused(crate::SessionLogEventRefusal::WaitNotOpen)) => {
                Ok(Some(session))
            }
            Err(error) => Err(error),
        }
    }
}
