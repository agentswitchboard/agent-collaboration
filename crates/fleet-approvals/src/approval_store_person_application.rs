//! Executing a person command consumes the loan it was admitted on.
use central_engine_model::{EngineTime, IdSource};
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_signin::{
    AdmittedApprovalFacts, AdmittedApprovalPersonOperation, RetainedDecisionRequest,
    approval_person_commands::{
        ApprovalDecideReply, ApprovalDecideRequest, ApprovalListReply, ApprovalListRequest,
        ApprovalReadReply, ApprovalReadRequest,
    },
};

use super::{ApprovalApplyFailure, ApprovalApplyingStore, person_commands::reply_address};
use crate::{
    ApprovalApplyingTime, ApprovalCommitScope, ApprovalPersonStoreTransaction,
    ApprovalReplyAddress, PendingApprovalEffects, PendingApprovalReply,
};

use super::lease_commands::LeaseAnswer;
use fleet_signin::approval_person_commands::ApprovalLeaseCommand;

pub enum PersonApprovalStoreReply {
    Lease(PendingApprovalReply<LeaseAnswer>),
    List(PendingApprovalReply<ApprovalListReply>),
    Read(Box<PendingApprovalReply<ApprovalReadReply>>),
    Decide(PendingApprovalReply<ApprovalDecideReply>),
}

pub struct PersonApprovalStoreOutput {
    pub reply: PersonApprovalStoreReply,
    pub address: ApprovalReplyAddress,
    pub effects: PendingApprovalEffects,
}

enum PersonApprovalAction<'loan> {
    Lease(AdmittedApprovalFacts<'loan, ApprovalLeaseCommand>),
    List(AdmittedApprovalFacts<'loan, ApprovalListRequest>),
    Read(AdmittedApprovalFacts<'loan, ApprovalReadRequest>),
    Decide(AdmittedApprovalFacts<'loan, ApprovalDecideRequest>),
    Retry(AdmittedApprovalFacts<'loan, RetainedDecisionRequest>),
}

/// A decision retry without permission can recover only an exact retained result.
pub async fn apply_person_command<Transaction: ApprovalPersonStoreTransaction>(
    command: AdmittedApprovalPersonOperation<'_, Transaction>,
    commit: &ApprovalCommitScope,
    row_ids: &mut dyn IdSource,
) -> Result<Option<PersonApprovalStoreOutput>, ApprovalApplyFailure> {
    apply_person_with_capabilities(command, commit, row_ids, None).await
}

pub async fn apply_person_with_capabilities<Transaction: ApprovalPersonStoreTransaction>(
    command: AdmittedApprovalPersonOperation<'_, Transaction>,
    commit: &ApprovalCommitScope,
    row_ids: &mut dyn IdSource,
    capabilities: Option<&dyn crate::ApprovalRunCapabilities>,
) -> Result<Option<PersonApprovalStoreOutput>, ApprovalApplyFailure> {
    let (transaction, action) = match command {
        AdmittedApprovalPersonOperation::Lease(command) => {
            let (loan, admitted) = command.into_application();
            (loan, PersonApprovalAction::Lease(admitted))
        }
        AdmittedApprovalPersonOperation::List(command) => {
            let (loan, admitted) = command.into_application();
            (loan, PersonApprovalAction::List(admitted))
        }
        AdmittedApprovalPersonOperation::Read(command) => {
            let (loan, admitted) = command.into_application();
            (loan, PersonApprovalAction::Read(admitted))
        }
        AdmittedApprovalPersonOperation::Decide(command) => {
            let (loan, admitted) = command.into_application();
            (loan, PersonApprovalAction::Decide(admitted))
        }
        AdmittedApprovalPersonOperation::Retry(command) => {
            let (loan, admitted) = command.into_application();
            (loan, PersonApprovalAction::Retry(admitted))
        }
    };
    let sampled = match &action {
        PersonApprovalAction::Lease(admitted) => admitted.sampled(),
        PersonApprovalAction::List(admitted) => admitted.sampled(),
        PersonApprovalAction::Read(admitted) => admitted.sampled(),
        PersonApprovalAction::Decide(admitted) => admitted.sampled(),
        PersonApprovalAction::Retry(admitted) => admitted.sampled(),
    };
    let time = ApprovalApplyingTime::read(transaction, sampled).await?;
    let retained_at = EngineTime::from_timestamp_millis(sampled.unix_millis())
        .ok_or_else(|| corrupt("approval_store.applying_time"))?;
    let mut store = ApprovalApplyingStore::new(commit, transaction, &(), &time, row_ids);
    store.capabilities = capabilities;
    let mut lease_written = false;
    let (reply, address) = match action {
        PersonApprovalAction::Lease(admitted) => {
            let (answer, changed) = store
                .apply_lease_command(admitted.identity(), admitted.request(), retained_at)
                .await?;
            lease_written = changed;
            let address = reply_address(admitted.identity());
            let pending = store.stage_reply(
                address.clone(),
                super::ApprovalTransitionOutput::with_reply(answer),
            );
            (PersonApprovalStoreReply::Lease(pending), address)
        }
        PersonApprovalAction::List(admitted) => {
            let request = admitted.request();
            let reply = store
                .list_person_requests(
                    admitted.identity(),
                    request.filter,
                    request.cursor.as_ref(),
                    request.session_id.as_ref(),
                    request.limit,
                )
                .await?;
            (
                PersonApprovalStoreReply::List(reply),
                reply_address(admitted.identity()),
            )
        }
        PersonApprovalAction::Read(admitted) => {
            let reply = store
                .read_person_request(admitted.identity(), &admitted.request().request_id)
                .await?;
            (
                PersonApprovalStoreReply::Read(Box::new(reply)),
                reply_address(admitted.identity()),
            )
        }
        PersonApprovalAction::Decide(admitted) => {
            let reply = store
                .decide_person_request(admitted.identity(), admitted.request().clone(), retained_at)
                .await?;
            (
                PersonApprovalStoreReply::Decide(reply),
                reply_address(admitted.identity()),
            )
        }
        PersonApprovalAction::Retry(admitted) => {
            let Some(reply) = store
                .replay_person_decision(
                    admitted.identity(),
                    &admitted.retained_decision(),
                    retained_at,
                )
                .await?
            else {
                return Ok(None);
            };
            (
                PersonApprovalStoreReply::Decide(reply),
                reply_address(admitted.identity()),
            )
        }
    };
    let settled_approval = !store.holder_offers.is_empty();
    let effects = store.finish_effects();
    if settled_approval || lease_written {
        time.persist(transaction).await?;
    }
    Ok(Some(PersonApprovalStoreOutput {
        reply,
        address,
        effects,
    }))
}
