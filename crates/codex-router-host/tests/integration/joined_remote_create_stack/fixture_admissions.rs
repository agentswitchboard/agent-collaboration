//! Interactive admission with the Mac owner's approval (`initiative/D119`, P1): an admit
//! without an approval id only raises it and stores nothing; the fixture's owner approves it
//! at the real Tokio Central, and the admit that carries its id registers the chat.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::panic_in_result_fn,
    reason = "Joined E2E admissions fail immediately on a refused fixture approval."
)]
use collaboration_central_tokio::test_support::MachineLinkFixture;
use switchboard_session_registration::{
    InteractiveAdmission, InteractiveAdmissionInput, InteractiveAdmissionOutcome,
    InteractiveAdmissionRefusal, InteractiveSessionAdmissionService,
};

/// Raises the owner's approval for `input`'s chat and answers its id, or the admission a
/// chat this Mac already holds answers at once.
pub(super) async fn raise_admission_approval(
    interactive: &InteractiveSessionAdmissionService,
    input: InteractiveAdmissionInput,
) -> Result<Result<String, InteractiveAdmission>, InteractiveAdmissionRefusal> {
    match interactive
        .admit(InteractiveAdmissionInput {
            approval_id: None,
            ..input
        })
        .await?
    {
        InteractiveAdmissionOutcome::PendingApproval(pending) => {
            Ok(Ok(pending.approval_id.as_str().to_owned()))
        }
        InteractiveAdmissionOutcome::Admitted(admitted) => Ok(Err(admitted)),
    }
}

/// Admits `input`'s chat as its Mac owner would let it in: raise, approve at Central, then
/// admit with the approved id. A chat this Mac already holds is re-admitted without asking.
pub(super) async fn admit_approved(
    central: &MachineLinkFixture,
    interactive: &InteractiveSessionAdmissionService,
    input: InteractiveAdmissionInput,
) -> Result<InteractiveAdmission, InteractiveAdmissionRefusal> {
    let approval_id = match raise_admission_approval(interactive, input.clone()).await? {
        Ok(approval_id) => approval_id,
        Err(admitted) => return Ok(admitted),
    };
    central
        .approve_session_as_owner(&approval_id)
        .await
        .unwrap();
    admitted(
        interactive
            .admit(InteractiveAdmissionInput {
                approval_id: Some(approval_id),
                ..input
            })
            .await?,
    )
}

/// The admission an outcome carries; an approved admit never waits again.
pub(super) fn admitted(
    outcome: InteractiveAdmissionOutcome,
) -> Result<InteractiveAdmission, InteractiveAdmissionRefusal> {
    match outcome {
        InteractiveAdmissionOutcome::Admitted(admitted) => Ok(admitted),
        InteractiveAdmissionOutcome::PendingApproval(pending) => {
            panic!("an approved admission waited again: {pending:?}")
        }
    }
}
