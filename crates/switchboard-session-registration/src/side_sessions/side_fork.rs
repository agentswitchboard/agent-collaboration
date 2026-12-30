//! Admission and replay of ephemeral forks belong to the registration owner.
use super::{
    Error, LeaseLifetime, PersonId, ProviderLaunchRegistration, ProviderSessionRegistration,
    Receipt, RequestId, SessionDesiredState, SessionReadAddress, SessionRef,
};
use switchboard_session_store::side_session_records::{ForkFailure, ForkRejection};
use switchboard_session_store_contracts::ProviderSessionRecord;

/// Provider facts only. The new session's identity belongs to its registration receipt.
pub enum ProviderForkOutcome {
    Created,
    Unsupported,
    NotAsked,
    NotKept,
    Refused,
    Lost,
}

impl ProviderSessionRegistration {
    pub async fn fork_side_session<F: Future<Output = ProviderForkOutcome>>(
        &self,
        target: &SessionRef,
        parent: &SessionReadAddress,
        owner: &PersonId,
        request: &RequestId,
        bounded: impl FnOnce(ProviderSessionRecord) -> Option<ProviderSessionRecord>,
        fork: impl FnOnce(ProviderSessionRecord, ProviderLaunchRegistration) -> F,
    ) -> Result<Receipt, Error> {
        if let Some((receipt, _)) = self.side_result(parent, owner, request).await? {
            return Ok(receipt);
        }
        let attempt: Result<(), Box<Receipt>> = async {
            let failed = || Receipt::ForkFailed(ForkFailure::ProviderFailed);
            let record = {
                let mut store = self.store.lock().await;
                if store
                    .side_session(target)
                    .await
                    .map_err(|_| failed())?
                    .is_some_and(|s| !matches!(s.lifetime, LeaseLifetime::Kept))
                {
                    return Err(Box::new(Receipt::ForkRefused(
                        ForkRejection::ParentIsEphemeral,
                    )));
                }
                store
                    .session_record(target)
                    .await
                    .map_err(|_| failed())?
                    .ok_or(Receipt::ForkRefused(ForkRejection::ChatNotLoaded))?
            };
            if record.desired_state != SessionDesiredState::Open {
                return Err(Box::new(Receipt::ForkRefused(ForkRejection::ParentNotOpen)));
            }

            let record =
                bounded(record).ok_or(Receipt::ForkRefused(ForkRejection::NotOfferedByAgent))?;
            let registration = self
                .prepare_owner_fork(&record)
                .await
                .map_err(|_| Receipt::ForkRefused(ForkRejection::NotPermitted))?;

            match fork(record, registration).await {
                ProviderForkOutcome::Created => Ok(()),
                ProviderForkOutcome::Unsupported => Err(Box::new(Receipt::ForkRefused(
                    ForkRejection::NotOfferedByAgent,
                ))),
                ProviderForkOutcome::Lost => {
                    Err(Box::new(Receipt::ForkFailed(ForkFailure::EndedUnknown)))
                }
                ProviderForkOutcome::NotAsked => {
                    Err(Box::new(Receipt::ForkRefused(ForkRejection::Busy)))
                }
                ProviderForkOutcome::Refused | ProviderForkOutcome::NotKept => {
                    Err(Box::new(failed()))
                }
            }
        }
        .await;
        match attempt {
            Ok(()) => self
                .side_result(parent, owner, request)
                .await?
                .map(|(receipt, _)| receipt)
                .ok_or(Error::NotFound),
            Err(answer) => self.side_rejection(owner, request, *answer).await,
        }
    }
}
