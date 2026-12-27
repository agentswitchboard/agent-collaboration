//! The store's production person commands take authority from fleet-signin.

use central_storage::StoreFailure;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_signin::{
    ApprovalPersonAdmission,
    approval_person_commands::{
        APPROVAL_PAGE_BODY_BUDGET_BYTES, ApprovalListFilter, ApprovalListReply, ApprovalReadReply,
        PersonApprovalPageLimit,
    },
};
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use super::{ApprovalApplyFailure, ApprovalApplyingStore, ApprovalTransitionOutput};
use crate::{
    ApprovalReplyAddress, ApprovalStoreTransaction, PendingApprovalReply,
    approval_store_reads::{PersonApprovalPageQuery, read_approval_request_page_for_person},
    approval_workspace_scope::ApprovalWorkspaceScope,
};

impl<Transaction, Sessions> ApprovalApplyingStore<'_, Transaction, Sessions>
where
    Transaction: ApprovalStoreTransaction,
{
    pub(super) async fn read_person_request(
        &mut self,
        admission: &ApprovalPersonAdmission,
        request_id: &ApprovalRequestId,
    ) -> Result<PendingApprovalReply<ApprovalReadReply>, ApprovalApplyFailure> {
        let scope =
            ApprovalWorkspaceScope::for_person_admission(self.transaction, admission).await?;
        let applied = self
            .read_person_approval(
                admission.organization(),
                admission.person(),
                request_id,
                &scope,
            )
            .await?;
        let reply = match applied.reply {
            Some(ref view) => ApprovalReadReply::Request { view: view.clone() },
            None => ApprovalReadReply::NotVisible {},
        };
        Ok(self.stage_reply(reply_address(admission), applied.replace_reply(reply)))
    }

    pub(super) async fn list_person_requests(
        &mut self,
        admission: &ApprovalPersonAdmission,
        filter: ApprovalListFilter,
        cursor: Option<&ApprovalRequestId>,
        session: Option<&CentralSessionId>,
        limit: PersonApprovalPageLimit,
    ) -> Result<PendingApprovalReply<ApprovalListReply>, ApprovalApplyFailure> {
        let address = reply_address(admission);
        if admission.organization() != self.transaction.organization_id() {
            return Ok(self.stage_reply(
                address,
                ApprovalTransitionOutput::with_reply(ApprovalListReply::Page {
                    items: Vec::new(),
                    next: None,
                }),
            ));
        }

        let at = self.sample_applying_time()?;
        let scope =
            ApprovalWorkspaceScope::for_person_admission(self.transaction, admission).await?;
        let mut records = read_approval_request_page_for_person(
            self.transaction,
            PersonApprovalPageQuery {
                organization: admission.organization(),
                scope: &scope,
                cursor,
                session,
                filter,
                at,
                limit: u16::from(limit),
            },
        )
        .await?;
        let page_size = usize::from(u16::from(limit));
        let more_fetched = records.len() > page_size;
        if more_fetched {
            records.truncate(page_size);
        }
        let mut entries = Vec::with_capacity(records.len());
        let mut ending_offers = Vec::new();
        for record in &records {
            let applied = self
                .read_selected_approval(
                    record,
                    &crate::ApprovalActor::Person(admission.person().clone()),
                    at,
                )
                .await?;
            let view = applied
                .reply
                .ok_or_else(|| corrupt("approval_request_destinations.people_page"))?;
            ending_offers.extend(applied.ending_offers);
            let include = match filter {
                ApprovalListFilter::All => true,
                ApprovalListFilter::Waiting => view.is_waiting(),
            };
            let request_id = view.request_id().clone();
            let listed_view = include
                .then(|| fit_legacy_list_view(&request_id, view, APPROVAL_PAGE_BODY_BUDGET_BYTES));
            entries.push((request_id, listed_view));
        }
        let reply =
            ApprovalListReply::fill_within(entries, more_fetched, APPROVAL_PAGE_BODY_BUDGET_BYTES)
                .map_err(|_| ApprovalApplyFailure::Store(StoreFailure::Unavailable))?;
        Ok(self.stage_reply(
            address,
            ApprovalTransitionOutput {
                reply,
                ending_offers,
            },
        ))
    }
}

/// Ensures a legacy `0.1.257` question whose combined offer + giver answer
/// exceeds the list page budget never stalls listing: falls back to its
/// `Standing { Decided { by } }` projection (omitting only the oversized giver
/// answer from the list row) while preserving fail-closed behavior if an offer
/// alone exceeds the budget.
fn fit_legacy_list_view(
    request_id: &ApprovalRequestId,
    view: approval_request_protocol::RequestView,
    budget_bytes: usize,
) -> approval_request_protocol::RequestView {
    if matches!(
        ApprovalListReply::fits_on_empty_page(request_id, &view, budget_bytes),
        Ok(true)
    ) {
        return view;
    }
    if let Some(standing) = view.standing_without_giver_answer()
        && matches!(
            ApprovalListReply::fits_on_empty_page(request_id, &standing, budget_bytes),
            Ok(true)
        )
    {
        tracing::warn!(
            request_id = %request_id,
            "legacy approval row exceeded page budget with giver answer; listing standing ending"
        );
        return standing;
    }
    view
}

pub(super) fn reply_address(admission: &ApprovalPersonAdmission) -> ApprovalReplyAddress {
    ApprovalReplyAddress::Person {
        organization: admission.organization().clone(),
        person: admission.person().clone(),
    }
}
