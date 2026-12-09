//! The approval waits a session's log had open at a pinned event N (R56, reader half).
//!
//! This is what the Mac saw, never the list of what is pending: a wait closed at N+1 still
//! reads open at N, and reading never acts on an approval. Which approval a wait was for is
//! shown only to a destination of that approval. The approval authority's own list is kept
//! apart; the adopted read contract carries it only as `Unavailable`, so it is never read from
//! the log and never shown empty.

use std::collections::BTreeMap;

use switchboard_session_calls::{
    AuthorityWaitingList, ObservedWait, ObservedWaitRequest, WaitingApprovalsBody,
};
use switchboard_session_events::{SessionLogReadError, SessionLogWriter};
use switchboard_session_log::{SessionLogEventPayload, SessionLogHistoryId};
use switchboard_session_ports::VerifiedReadPrincipal;
use workspace_ids::{HistoryId, PinId};

use crate::read_service_ports::ApprovalWaitDisclosure;

/// The pinned cut whose waits are read.
pub(crate) struct WaitsCut<'cut> {
    pub(crate) pin_id: &'cut PinId,
    pub(crate) history_id: &'cut SessionLogHistoryId,
    pub(crate) wire_history: &'cut HistoryId,
    pub(crate) as_of: u64,
    pub(crate) replay_batch: u32,
}

impl WaitsCut<'_> {
    /// Every wait opened at or before N and not closed by N, oldest first.
    pub(crate) async fn read(
        &self,
        writer: &SessionLogWriter,
        principal: &VerifiedReadPrincipal,
        disclosure: &dyn ApprovalWaitDisclosure,
    ) -> Result<WaitingApprovalsBody, SessionLogReadError> {
        let mut open: BTreeMap<String, (u64, Option<switchboard_session_payloads::TurnId>)> =
            BTreeMap::new();
        let mut after = 0;
        while after < self.as_of {
            let batch = writer
                .events_after(self.history_id, after, self.replay_batch)
                .await?;
            let Some(last) = batch.last() else { break };
            after = last.event_number;
            for event in batch {
                if event.event_number > self.as_of {
                    break;
                }
                match event.record.payload {
                    SessionLogEventPayload::ApprovalWaitOpened {
                        private_ref,
                        turn_id,
                        ..
                    } => {
                        open.insert(private_ref, (event.event_number, turn_id));
                    }
                    SessionLogEventPayload::ApprovalWaitClosed { private_ref, .. } => {
                        open.remove(&private_ref);
                    }
                    _ => {}
                }
            }
        }
        let mut observed: Vec<(u64, ObservedWait)> = open
            .into_iter()
            .map(|(private_ref, (opened_at, turn))| {
                let request = disclosure
                    .destination_request(principal, &private_ref)
                    .map_or(ObservedWaitRequest::Redacted, |approval_request_id| {
                        ObservedWaitRequest::Visible {
                            approval_request_id,
                        }
                    });
                (
                    opened_at,
                    ObservedWait {
                        opened_at: opened_at.into(),
                        turn,
                        request,
                    },
                )
            })
            .collect();
        observed.sort_by_key(|(opened_at, _)| *opened_at);
        Ok(WaitingApprovalsBody {
            pin_id: self.pin_id.clone(),
            history_id: self.wire_history.clone(),
            as_of: self.as_of.into(),
            observed: observed.into_iter().map(|(_, wait)| wait).collect(),
            authority: AuthorityWaitingList::Unavailable,
        })
    }
}
