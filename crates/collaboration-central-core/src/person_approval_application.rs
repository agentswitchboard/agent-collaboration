//! The person approval transaction rechecks socket authority and applies lifecycle changes.

use central_engine_model::IdSource as EngineIdSource;
use central_person_link::PersonSocketAttachment;
use central_storage::{AlarmPublicationFailure, StoreFailure};
use fleet_approvals::{
    ApprovalApplyFailure, ApprovalCommitOwner, ApprovalCommitProof, ApprovalCommitScope,
    ApprovalPersonStoreTransaction, CommittedApprovalEffects, PersonApprovalStoreOutput,
    PersonApprovalStoreReply, apply_person_with_capabilities, complete_approval_commit,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::IdSource;
use fleet_signin::{
    admit_person_link_approval,
    approval_person_commands::{
        ApprovalDecideReply, ApprovalListReply, ApprovalPersonOperation, ApprovalReadReply,
    },
    person_proof::AdmissionRefusal,
};
use futures_util::future::BoxFuture;
#[cfg(feature = "test-support")]
use workspace_ids::RequestId;

pub enum PersonApprovalAnswer {
    Lease(fleet_approvals::LeaseAnswer),
    Refused(AdmissionRefusal),
    List(ApprovalListReply),
    Read(Box<ApprovalReadReply>),
    Decide(ApprovalDecideReply),
}

/// Opens and commits the physical organization transaction on the host.
pub trait PersonApprovalTransactions: Send + Sync + 'static {
    fn apply_and_commit<'request>(
        &'request self,
        application: PersonApprovalApplication,
        scope: ApprovalCommitScope,
    ) -> BoxFuture<'request, Result<AppliedPersonApproval, StoreFailure>>;

    fn delivery_after_commit(
        &self,
        offers: CommittedApprovalEffects,
    ) -> Option<crate::LinkCallCompletion>;
}

/// Verified input for the current organization turn. Only Core builds this.
pub struct PersonApprovalApplication {
    connection: PersonSocketAttachment,
    operation: ApprovalPersonOperation,
}

impl PersonApprovalApplication {
    pub(super) fn from_person_link(
        connection: &PersonSocketAttachment,
        operation: ApprovalPersonOperation,
    ) -> Self {
        Self {
            connection: connection.clone(),
            operation,
        }
    }

    pub(super) async fn commit(
        self,
        transactions: &dyn PersonApprovalTransactions,
    ) -> Result<(ApprovalCommitProof, AppliedPersonApproval), StoreFailure> {
        complete_approval_commit(PersonApprovalCommit {
            transactions,
            application: self,
        })
        .await
    }

    pub fn organization(&self) -> &OrganizationId {
        self.connection.organization()
    }

    pub async fn apply(
        self,
        transaction: &mut impl ApprovalPersonStoreTransaction,
        commit: &ApprovalCommitScope,
        ids: &dyn IdSource,
    ) -> Result<AppliedPersonApproval, StoreFailure> {
        self.apply_with_capabilities(transaction, commit, ids, None)
            .await
    }

    pub async fn apply_with_capabilities(
        self,
        transaction: &mut impl ApprovalPersonStoreTransaction,
        commit: &ApprovalCommitScope,
        ids: &dyn IdSource,
        capabilities: Option<&dyn fleet_approvals::ApprovalRunCapabilities>,
    ) -> Result<AppliedPersonApproval, StoreFailure> {
        let admission =
            admit_person_link_approval(&self.connection, self.operation, transaction).await?;
        let command = match admission {
            Ok(command) => command,
            Err(refusal) => return Ok(AppliedPersonApproval::refused(refusal)),
        };
        let mut ids = ApprovalIds(ids);
        let result = apply_person_with_capabilities(command, commit, &mut ids, capabilities)
            .await
            .map_err(apply_failure)?;
        Ok(match result {
            Some(result) => AppliedPersonApproval::admitted(result),
            None => AppliedPersonApproval::refused(AdmissionRefusal::NotPermitted),
        })
    }

    #[cfg(feature = "test-support")]
    pub(super) fn decide_operation_id(&self) -> Option<&RequestId> {
        match &self.operation {
            ApprovalPersonOperation::Lease(command) => command.operation_id(),
            ApprovalPersonOperation::Decide(request) => Some(&request.operation_id),
            ApprovalPersonOperation::List(_) | ApprovalPersonOperation::Read(_) => None,
        }
    }
}

fn apply_failure(error: ApprovalApplyFailure) -> StoreFailure {
    match error {
        ApprovalApplyFailure::Store(error) => error,
        ApprovalApplyFailure::Lifecycle(_) | ApprovalApplyFailure::GuardChanged => {
            StoreFailure::Unavailable
        }
    }
}

struct ApprovalIds<'request>(&'request dyn IdSource);

impl EngineIdSource for ApprovalIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

enum ApplyingOutcome {
    Refused(AdmissionRefusal),
    Admitted(Box<PersonApprovalStoreOutput>),
}

/// Can be published only by the completion of the matching host transaction.
pub struct AppliedPersonApproval {
    outcome: ApplyingOutcome,
    publication_failure: Option<AlarmPublicationFailure>,
}

impl AppliedPersonApproval {
    #[cfg(feature = "test-support")]
    pub(super) fn is_admitted(&self) -> bool {
        matches!(&self.outcome, ApplyingOutcome::Admitted(_))
    }

    fn refused(reason: AdmissionRefusal) -> Self {
        Self {
            outcome: ApplyingOutcome::Refused(reason),
            publication_failure: None,
        }
    }

    fn admitted(output: PersonApprovalStoreOutput) -> Self {
        Self {
            outcome: ApplyingOutcome::Admitted(Box::new(output)),
            publication_failure: None,
        }
    }

    #[must_use]
    pub fn with_publication_failure(mut self, failure: Option<AlarmPublicationFailure>) -> Self {
        self.publication_failure = failure;
        self
    }

    pub(super) const fn publication_failure(&self) -> Option<AlarmPublicationFailure> {
        self.publication_failure
    }

    pub(super) fn publish(
        self,
        commit: &ApprovalCommitProof,
    ) -> Result<(PersonApprovalAnswer, CommittedApprovalEffects), StoreFailure> {
        let PersonApprovalStoreOutput {
            reply,
            address,
            effects,
        } = match self.outcome {
            ApplyingOutcome::Refused(reason) => {
                return Ok((
                    PersonApprovalAnswer::Refused(reason),
                    CommittedApprovalEffects::default(),
                ));
            }
            ApplyingOutcome::Admitted(output) => *output,
        };
        let offers = effects
            .release(commit)
            .map_err(|_| StoreFailure::Unavailable)?;
        let answer = match reply {
            PersonApprovalStoreReply::Lease(pending) => pending
                .take_for_recipient(commit, &address)
                .map(PersonApprovalAnswer::Lease),
            PersonApprovalStoreReply::List(pending) => pending
                .take_for_recipient(commit, &address)
                .map(PersonApprovalAnswer::List),
            PersonApprovalStoreReply::Read(pending) => (*pending)
                .take_for_recipient(commit, &address)
                .map(|reply| PersonApprovalAnswer::Read(Box::new(reply))),
            PersonApprovalStoreReply::Decide(pending) => pending
                .take_for_recipient(commit, &address)
                .map(PersonApprovalAnswer::Decide),
        }
        .map_err(|_| StoreFailure::Unavailable)?;
        Ok((answer, offers))
    }
}

struct PersonApprovalCommit<'request> {
    transactions: &'request dyn PersonApprovalTransactions,
    application: PersonApprovalApplication,
}

impl<'request> ApprovalCommitOwner<AppliedPersonApproval> for PersonApprovalCommit<'request> {
    type Error = StoreFailure;
    type Commit = BoxFuture<'request, Result<AppliedPersonApproval, StoreFailure>>;

    fn apply_and_commit(self, scope: ApprovalCommitScope) -> Self::Commit {
        self.transactions.apply_and_commit(self.application, scope)
    }
}
