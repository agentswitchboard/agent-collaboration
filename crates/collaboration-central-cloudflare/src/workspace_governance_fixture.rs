//! Test support: workspace governance (`workspace-collaboration/DEL-04`) on
//! this object's own runtime, through the entry points the Tokio fixtures
//! call, so both hosts prove membership and Ask-to-Join with one contract.
use crate::workspace_central_object::{CentralObject, OrganizationId};
use central_link_protocol::person_link_rpc::{
    PersonSessionApprovalOp, UpdateOrgWorkspaceSettings, WorkspaceJoinRequestOp,
    WorkspaceMembershipRequest,
};
use central_storage::StoreFailure;
use collaboration_central_core::identity_contract::AuthorizationRevision;
use fleet_signin::FleetPermission;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use workspace_ids::{PersonId, RequestId};

/// One governance call as a named person with the given organization
/// permissions and second-factor freshness, or one Sign-in floor delivery.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GovernanceFixtureCall {
    Floor {
        revision: AuthorizationRevision,
    },
    CreateWorkspace {
        caller: FixtureGovernanceCaller,
        operation_id: RequestId,
        name: String,
    },
    Membership {
        caller: FixtureGovernanceCaller,
        request: WorkspaceMembershipRequest,
    },
    JoinRequest {
        caller: FixtureGovernanceCaller,
        op: WorkspaceJoinRequestOp,
    },
    OrgSettings {
        caller: FixtureGovernanceCaller,
        request: UpdateOrgWorkspaceSettings,
    },
    /// A Mac owner's session approval call (`initiative/D119`, P1).
    SessionApproval {
        caller: FixtureGovernanceCaller,
        op: PersonSessionApprovalOp,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FixtureGovernanceCaller {
    person: PersonId,
    permissions: Vec<FleetPermission>,
    second_factor_fresh: bool,
}

/// What the object answered: the call's own serialized reply, a store
/// failure exactly as the runtime returned it, or a refused floor.
#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum GovernanceFixtureAnswer {
    Answered { reply: Value },
    Failed { failure: StoreFailure },
    FloorRefused { reason: String },
}

pub(crate) async fn run(
    object: &CentralObject,
    organization: OrganizationId,
    call: GovernanceFixtureCall,
) -> worker::Result<GovernanceFixtureAnswer> {
    let runtime = object.runtime(organization).await?;
    let caller = |caller: FixtureGovernanceCaller| {
        let runtime = runtime.clone();
        async move {
            runtime
                .governance_caller(
                    &caller.person,
                    caller.permissions,
                    caller.second_factor_fresh,
                )
                .await
        }
    };
    let answered = match call {
        GovernanceFixtureCall::Floor { revision } => {
            return Ok(
                match runtime.deliver_authorization_revision(&revision).await {
                    Ok(acknowledged) => GovernanceFixtureAnswer::Answered {
                        reply: serde_json::to_value(acknowledged)?,
                    },
                    Err(refused) => GovernanceFixtureAnswer::FloorRefused {
                        reason: refused.to_string(),
                    },
                },
            );
        }
        GovernanceFixtureCall::CreateWorkspace {
            caller: who,
            operation_id,
            name,
        } => match caller(who).await {
            Ok(caller) => runtime
                .create_workspace_as(&caller, &operation_id, &name)
                .await
                .map(serde_json::to_value),
            Err(failure) => Err(failure),
        },
        GovernanceFixtureCall::Membership {
            caller: who,
            request,
        } => match caller(who).await {
            Ok(caller) => runtime
                .execute_workspace_membership(&caller, request)
                .await
                .map(serde_json::to_value),
            Err(failure) => Err(failure),
        },
        GovernanceFixtureCall::JoinRequest { caller: who, op } => match caller(who).await {
            Ok(caller) => runtime
                .execute_workspace_join_request(&caller, op)
                .await
                .map(serde_json::to_value),
            Err(failure) => Err(failure),
        },
        GovernanceFixtureCall::OrgSettings {
            caller: who,
            request,
        } => match caller(who).await {
            Ok(caller) => runtime
                .execute_org_workspace_settings(&caller, request)
                .await
                .map(serde_json::to_value),
            Err(failure) => Err(failure),
        },
        GovernanceFixtureCall::SessionApproval { caller: who, op } => match caller(who).await {
            Ok(caller) => runtime
                .execute_person_session_approval(&caller, op)
                .await
                .map(serde_json::to_value),
            Err(failure) => Err(failure),
        },
    };
    Ok(match answered {
        Ok(reply) => GovernanceFixtureAnswer::Answered { reply: reply? },
        Err(failure) => GovernanceFixtureAnswer::Failed { failure },
    })
}
