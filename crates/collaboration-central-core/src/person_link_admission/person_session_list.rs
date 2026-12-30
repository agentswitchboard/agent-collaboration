//! A signed-in person lists the sessions they may read (`sessions/DEL-22`).
use crate::WorkspaceRuntime;
use crate::person_session_reads::{PersonSessionQuery, read_person_sessions};
use crate::workspace_governance_store::workspace_access::ActiveWorkspaces;
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LINK_MAX_EGRESS_TEXT_BYTES,
    LinkFrame, TypedCallResult, encode_text,
    person_link_rpc::{
        ListPersonSessions, ListPersonSessionsRpc, PersonSessionPage, PersonSessionPageBudgetError,
        PersonSessionSummary,
    },
};
use central_person_link::{PersonClientType, PersonSocketAttachment};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_model::workspace_membership::WorkspacePermission;

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The caller holds the central turn, so the memberships deciding which
    /// workspaces are readable and the sessions read from them come from one
    /// store state. Every page is decided afresh: a continuation cursor
    /// carries a position, never an authority. A page stops early when its
    /// whole reply frame would pass the link's egress limit.
    pub(super) async fn read_person_session_page(
        &self,
        connection: &PersonSocketAttachment,
        request: ListPersonSessions,
        correlation: &CorrelationId,
        target: &OrganizationId,
    ) -> Result<PersonSessionPage, StoreFailure> {
        if connection.client_type() == PersonClientType::TuiGateway
            && connection.target_machine_id().is_none()
        {
            return Err(StoreFailure::Unavailable);
        }
        let host = self.execution.statement_host();
        let readable = ActiveWorkspaces::read(
            host,
            connection.organization().as_str(),
            connection.person(),
        )
        .await?
        .holding(WorkspacePermission::ReadSessions);
        let limit = request.limit.get();
        let (mut sessions, skipped) = read_person_sessions(
            host,
            PersonSessionQuery {
                readable_workspaces: &readable,
                person: connection.person(),
                target_machine_id: connection.target_machine_id(),
                title_contains: request.title_contains.as_ref(),
                after: request.after.as_ref(),
                read_limit: limit + 1,
            },
        )
        .await?;
        let unreadable_records =
            u32::try_from(skipped.count()).map_err(|_| StoreFailure::Unavailable)?;
        if unreadable_records > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::PersonSessions,
                    skipped,
                });
        }
        let more = sessions.len() > usize::from(limit);
        sessions.truncate(usize::from(limit));
        // Budget the exact page the reader can decode. Keep the server's
        // skipped-row observation even when the client cannot accept a count.
        if !request.include_extended_metadata {
            for session in &mut sessions {
                session.working_folder = None;
                session.summary = None;
                session.closed_at = None;
            }
        }
        fill_reply_frame(
            sessions,
            more,
            (request.include_extended_metadata && unreadable_records > 0)
                .then_some(unreadable_records),
            correlation,
            target,
        )
        .map_err(|_| StoreFailure::Unavailable)
    }
}

/// The longest prefix of `fetched`, in walk order, whose whole reply frame for
/// `correlation` and `target` stays within the link's egress limit, so the
/// answer is never replaced by `CentralFault` (V21). `more_fetched` says the
/// store holds sessions after `fetched`.
pub(crate) fn fill_reply_frame(
    fetched: Vec<PersonSessionSummary>,
    more_fetched: bool,
    unreadable_records: Option<u32>,
    correlation: &CorrelationId,
    target: &OrganizationId,
) -> Result<PersonSessionPage, PersonSessionPageBudgetError> {
    let mut empty = PersonSessionPage {
        unreadable_records: None,
        sessions: Vec::new(),
        next: None,
    };
    let empty_page_bytes = serde_json::to_vec(&empty)
        .map_err(|_| PersonSessionPageBudgetError::Unencodable)?
        .len();
    // The frame embeds the page's JSON verbatim, so everything around the
    // page costs exactly what it costs around an empty page.
    empty.unreadable_records = unreadable_records;
    let budget_bytes = reply_frame_len(correlation, target, &empty)?
        .checked_sub(empty_page_bytes)
        .and_then(|around_page| LINK_MAX_EGRESS_TEXT_BYTES.checked_sub(around_page))
        .ok_or(PersonSessionPageBudgetError::Unencodable)?;
    let mut page = PersonSessionPage::fill_within(fetched, more_fetched, budget_bytes)?;
    page.unreadable_records = unreadable_records;
    if reply_frame_len(correlation, target, &page)? > LINK_MAX_EGRESS_TEXT_BYTES {
        return Err(PersonSessionPageBudgetError::Unencodable);
    }
    Ok(page)
}

/// The encoded length of the whole reply frame Central sends for `page`.
pub(crate) fn reply_frame_len(
    correlation: &CorrelationId,
    target: &OrganizationId,
    page: &PersonSessionPage,
) -> Result<usize, PersonSessionPageBudgetError> {
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: correlation.clone(),
        result: Box::new(TypedCallResult::Answered {
            reply: ListPersonSessionsRpc::reply(Envelope {
                target: target.clone(),
                body: page.clone(),
            }),
        }),
    });
    encode_text(&frame, FrameDirection::ToRouter)
        .map(|text| text.len())
        .map_err(|_| PersonSessionPageBudgetError::Unencodable)
}

#[cfg(test)]
#[path = "person_session_list_test.rs"]
mod tests;
