//! The person link's session list (`sessions/DEL-22`, R57): every session
//! the signed-in person may read, newest registration first.
use central_link_protocol::person_link_rpc::{
    ListPersonSessions, PERSON_SESSION_PAGE_LIMIT, PersonSessionCursor, PersonSessionPageLimit,
    PersonSessionSummary,
};
use fleet_identity_protocol::SessionTitle;

use super::{CallFailure, PersonLinkClient};
use crate::{
    PersonLinkError,
    connection_machine::{PersonCall, PersonReply},
};

impl PersonLinkClient {
    /// Every readable session whose title contains `title_contains` (or every
    /// one), fetched page by page. Central decides each page afresh, so a
    /// session the person may no longer read is absent from later pages.
    pub async fn list_sessions(
        &mut self,
        title_contains: Option<SessionTitle>,
    ) -> Result<Vec<PersonSessionSummary>, PersonLinkError> {
        let limit = PersonSessionPageLimit::try_from(PERSON_SESSION_PAGE_LIMIT)
            .map_err(|_| PersonLinkError::SessionCursor)?;
        let mut after: Option<PersonSessionCursor> = None;
        let mut sessions = Vec::new();
        loop {
            let reply = self
                .call(PersonCall::ListSessions(ListPersonSessions {
                    include_extended_metadata: true,
                    title_contains: title_contains.clone(),
                    after: after.clone(),
                    limit,
                }))
                .await
                .map_err(CallFailure::read_error)?;
            let PersonReply::Sessions(page) = reply else {
                return Err(PersonLinkError::Protocol);
            };
            sessions.extend(page.sessions);
            match page.next {
                Some(next) if walks_forward(after.as_ref(), &next) => after = Some(next),
                Some(_) => return Err(PersonLinkError::SessionCursor),
                None => return Ok(sessions),
            }
        }
    }
}

/// The walk is newest first: a continuation must name a session strictly
/// before the previous one in `(registered_at, central_session_id)` order.
fn walks_forward(previous: Option<&PersonSessionCursor>, next: &PersonSessionCursor) -> bool {
    previous.is_none_or(|previous| {
        (&next.registered_at, &next.central_session_id)
            < (&previous.registered_at, &previous.central_session_id)
    })
}

#[cfg(test)]
#[path = "session_list_calls_test.rs"]
mod tests;
