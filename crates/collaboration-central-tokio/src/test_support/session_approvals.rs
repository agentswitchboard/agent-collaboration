//! The Mac owner's side of a session approval (`initiative/D119`, P1) on a
//! fixture Central: the organization owner who approved every fixture
//! machine's login becomes an active member of the session workspace with
//! active floors, then decides approvals with a fresh second factor.
use super::MachineLinkFixture;
use central_link_protocol::person_link_rpc::{
    JoinRequestDecision, PersonSessionApprovalOp, PersonSessionApprovalReply,
};
use central_storage::BatchOutcome;
use collaboration_central_conformance::{
    ConformanceResult as Result, session_link_scenarios, signin_fixtures as signed,
};
use serde_json::json;
use workspace_ids::PersonId;

impl MachineLinkFixture {
    /// Delivers the organization floor and the owner's active person floor,
    /// and stores the owner's active membership in
    /// [`session_link_scenarios::SESSION_WORKSPACE`]. Run once per fixture
    /// before [`Self::approve_session_as_owner`].
    pub async fn seat_owner_for_session_approvals(&self) -> Result<()> {
        let runtime = self.host.central(&self.organization_id).await?;
        for floor in [
            json!({"kind":"organization", "organizationId":signed::ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":signed::POLICY}),
            json!({"kind":"person", "organizationId":signed::ORGANIZATION,
                "personId":signed::OWNER, "subjectId":signed::OWNER_SUBJECT, "revision":4,
                "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor)?)
                .await?;
        }
        match runtime
            .runtime()
            .statement_host()
            .run_batch(session_link_scenarios::session_workspace_member_batch(
                signed::OWNER,
            ))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(()),
            other => Err(format!("the owner's membership was not stored: {other:?}").into()),
        }
    }

    /// Approves `approval_id` as the fixture machines' owner with a fresh
    /// second factor; the approval id doubles as the decision's operation id.
    pub async fn approve_session_as_owner(&self, approval_id: &str) -> Result<()> {
        let runtime = self.host.central(&self.organization_id).await?;
        let owner: PersonId = signed::OWNER.parse()?;
        let caller = runtime.governance_caller(&owner, Vec::new(), true).await?;
        let reply = runtime
            .execute_person_session_approval(
                &caller,
                PersonSessionApprovalOp::DecideSessionApproval {
                    operation_id: approval_id.parse()?,
                    approval_id: approval_id.parse()?,
                    decision: JoinRequestDecision::Approve,
                },
            )
            .await?;
        match reply {
            PersonSessionApprovalReply::Decided { .. } => Ok(()),
            other => Err(format!("the owner's approval was refused: {other:?}").into()),
        }
    }
}
