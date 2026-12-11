//! Who a verified MCP caller is, read live from Central's own rows at every
//! call and again at arming (gate 1 and the session-liveness fence, R4): an
//! active member, a live admitted machine session whose machine is still
//! allowed into the workspace, or an active single-home Workspace Bot.
use super::policy_evaluator::PolicySubject;
use super::sql_columns::{decode_one, text_value};
use super::tool_approval_rows::Requester;
use crate::workspace_governance_store::workspace_access::active_generation_granting;
use central_link_protocol::mcp_control_plane_rpc::McpCallerProvenance;
use central_storage::{Statement, StoreFailure};
use fleet_contracts::WorkspaceDirectory;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::CentralStore;
use fleet_signin::authorization_floor_store::{read_organization_floor, read_person_floor};
use fleet_signin::person_proof::{OrganizationFloorState, PersonFloorState};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{
    CentralSessionId, MachineId, PersonId, RouterRunId, WorkspaceBotId, WorkspaceId,
};
use workspace_model::WorkspaceState;
use workspace_model::workspace_membership::WorkspacePermission;

/// The caller a Stage 1 JWT named, after Central verified its signature,
/// audience, organization, workspace and expiry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum McpCallerIdentity {
    MachineSession {
        central_session_id: CentralSessionId,
        machine_id: MachineId,
        router_run_id: Option<RouterRunId>,
    },
    Person {
        person_id: PersonId,
    },
    WorkspaceBot {
        bot_id: WorkspaceBotId,
    },
}

/// A verified caller in one workspace.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedMcpCaller {
    pub workspace: WorkspaceId,
    pub identity: McpCallerIdentity,
}

impl VerifiedMcpCaller {
    /// The operation-key principal: one caller never coalesces onto another's
    /// operation (V3 verified-principal isolation).
    pub(crate) fn principal(&self) -> String {
        match &self.identity {
            McpCallerIdentity::MachineSession {
                central_session_id, ..
            } => format!("machine_session:{central_session_id}"),
            McpCallerIdentity::Person { person_id } => format!("person:{person_id}"),
            McpCallerIdentity::WorkspaceBot { bot_id } => format!("workspace_bot:{bot_id}"),
        }
    }

    pub(crate) fn provenance(&self) -> McpCallerProvenance {
        match &self.identity {
            McpCallerIdentity::MachineSession {
                central_session_id,
                machine_id,
                router_run_id,
            } => McpCallerProvenance::MachineSession {
                central_session_id: central_session_id.clone(),
                machine_id: machine_id.clone(),
                router_run_id: router_run_id.clone(),
            },
            McpCallerIdentity::Person { person_id } => McpCallerProvenance::PersonOauth {
                person_id: person_id.clone(),
            },
            McpCallerIdentity::WorkspaceBot { bot_id } => McpCallerProvenance::WorkspaceBot {
                bot_id: bot_id.clone(),
            },
        }
    }
}

/// A caller who belongs to the workspace right now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CallerStanding {
    pub subject: PolicySubject,
    /// The caller's own live fence: membership or allowance generation.
    pub generation: i64,
    /// The person behind the call and their live Sign-in pins; `None` for a bot.
    pub requester: Option<Requester>,
}

/// The person's live Sign-in standing, when both floors are active.
pub(crate) async fn person_requester(
    host: &impl CentralStore,
    organization: &OrganizationId,
    person: &PersonId,
) -> Result<Option<Requester>, StoreFailure> {
    let organization_floor = read_organization_floor(host, organization.as_str()).await?;
    let person_floor = read_person_floor(host, organization.as_str(), person.as_str()).await?;
    Ok(match (organization_floor, person_floor) {
        (Some(organization_floor), Some(person_floor))
            if organization_floor.state == OrganizationFloorState::Active
                && person_floor.state == PersonFloorState::Active =>
        {
            Some(Requester {
                person: person.clone(),
                org_revision: organization_floor.revision.get(),
                person_revision: person_floor.revision.get(),
            })
        }
        _ => None,
    })
}

/// A person's active membership generation in `workspace`, if they hold one.
pub(crate) async fn active_member_generation(
    host: &impl CentralStore,
    organization: &OrganizationId,
    workspace: &WorkspaceId,
    person: &PersonId,
) -> Result<Option<i64>, StoreFailure> {
    Ok(active_generation_granting(
        host,
        organization.as_str(),
        workspace,
        person,
        WorkspacePermission::ViewWorkspace,
    )
    .await?
    .and_then(|generation| i64::try_from(generation.get()).ok()))
}

/// Read the caller's standing now; `None` when they do not belong.
pub(crate) async fn read_caller_standing(
    host: &impl CentralStore,
    organization: &OrganizationId,
    caller: &VerifiedMcpCaller,
) -> Result<Option<CallerStanding>, StoreFailure> {
    let workspace = CentralWorkspaceDirectory::new(host)
        .read_by_id(&caller.workspace)
        .await?;
    if workspace.is_none_or(|workspace| workspace.state != WorkspaceState::Active) {
        return Ok(None);
    }
    match &caller.identity {
        McpCallerIdentity::Person { person_id } => {
            let Some(generation) =
                active_member_generation(host, organization, &caller.workspace, person_id).await?
            else {
                return Ok(None);
            };
            let Some(requester) = person_requester(host, organization, person_id).await? else {
                return Ok(None);
            };
            Ok(Some(CallerStanding {
                subject: PolicySubject::Person(person_id.clone()),
                generation,
                requester: Some(requester),
            }))
        }
        McpCallerIdentity::MachineSession {
            central_session_id,
            machine_id,
            ..
        } => {
            machine_session_standing(host, organization, caller, central_session_id, machine_id)
                .await
        }
        McpCallerIdentity::WorkspaceBot { bot_id } => {
            let rows = host
                .read(Statement {
                    sql: "SELECT bot_state FROM actor_workspace_bots WHERE bot_id=? AND workspace_id=?",
                    args: vec![text_value(bot_id), text_value(&caller.workspace)],
                })
                .await?;
            let active = decode_one(&rows, "actor_workspace_bots", |row| {
                Ok(row.text("bot_state")? == "active")
            })?;
            Ok(active.unwrap_or(false).then(|| CallerStanding {
                subject: PolicySubject::WorkspaceBot(bot_id.clone()),
                generation: 1,
                requester: None,
            }))
        }
    }
}

/// The live machine-session fence: the session is active in this workspace
/// on this machine, and the machine's allowance into the workspace stands.
async fn machine_session_standing(
    host: &impl CentralStore,
    organization: &OrganizationId,
    caller: &VerifiedMcpCaller,
    session: &CentralSessionId,
    machine: &MachineId,
) -> Result<Option<CallerStanding>, StoreFailure> {
    // The machine's enrolled owner, under the session's own standing
    // enrollment, is the person behind a session's call.
    let rows = host
        .read(Statement {
            sql: "SELECT a.allowance_generation,e.approved_by_person_id FROM actor_machine_sessions s JOIN login_machine_allowances a ON a.machine_id=s.current_machine_id AND a.workspace_id=s.workspace_id JOIN login_machine_approvals e ON e.approval_id=s.current_enrollment_id AND e.machine_id=s.current_machine_id AND e.state='enrolled' WHERE s.central_session_id=? AND s.current_machine_id=? AND s.workspace_id=? AND s.session_state='active' AND a.state='active'",
            args: vec![
                text_value(session),
                text_value(machine),
                text_value(&caller.workspace),
            ],
        })
        .await?;
    let Some((generation, owner)) = decode_one(&rows, "actor_machine_sessions", |row| {
        Ok((
            row.counter("allowance_generation")?,
            row.parsed::<PersonId>("approved_by_person_id")?,
        ))
    })?
    else {
        return Ok(None);
    };
    let Some(requester) = person_requester(host, organization, &owner).await? else {
        return Ok(None);
    };
    Ok(Some(CallerStanding {
        subject: PolicySubject::Machine(machine.clone()),
        generation,
        requester: Some(requester),
    }))
}
