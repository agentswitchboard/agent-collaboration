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
use fleet_runtime_ports::workspace_decode_error::corrupt;
use fleet_signin::authorization_floor_store::{read_organization_floor, read_person_floor};
use fleet_signin::person_proof::{OrganizationFloorState, PersonFloorState};
use fleet_workspace_directory::CentralWorkspaceDirectory;
use workspace_ids::{CentralSessionId, MachineId, PersonId, WorkspaceId};
use workspace_model::WorkspaceState;
use workspace_model::workspace_membership::WorkspacePermission;

pub use fleet_signin::mcp_portal_token::McpPortalCallerClaim as McpCallerIdentity;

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
        self.identity.subject()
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
    pub attachment_generation: Option<i64>,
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
                attachment_generation: None,
                requester: Some(requester),
            }))
        }
        McpCallerIdentity::MachineSession {
            central_session_id,
            machine_id,
            router_run_id,
        } => {
            machine_session_standing(
                host,
                organization,
                caller,
                central_session_id,
                machine_id,
                router_run_id.as_ref(),
            )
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
                attachment_generation: None,
                requester: None,
            }))
        }
    }
}

// Pin the identity lookups to their primary keys. Otherwise SQLite can start
// with a machine's active enrollment and use the enrollment index instead.
// Both the initial read and the commit guard bind the claimed run to the
// session's current enrollment. A caller without a run claim omits this clause.
macro_rules! live_router_run {
    () => {
        " AND EXISTS (SELECT 1 FROM approval_router_runs r
         INDEXED BY sqlite_autoindex_approval_router_runs_1
         WHERE r.router_run_id=? AND r.organization_id=?
         AND r.machine_id=s.current_machine_id AND r.enrollment_id=s.current_enrollment_id
         AND r.retired_at IS NULL)"
    };
}
pub(super) use live_router_run;

// The enrolled owner is the person behind this session's call.
macro_rules! standing_sql {
    ($run:expr) => {
        concat!(
            "SELECT a.allowance_generation, s.attachment_generation, e.approved_by_person_id
             FROM actor_machine_sessions s INDEXED BY sqlite_autoindex_actor_machine_sessions_1
             JOIN login_machine_allowances a
               ON a.machine_id=s.current_machine_id AND a.workspace_id=s.workspace_id
             JOIN login_machine_approvals e INDEXED BY sqlite_autoindex_login_machine_approvals_1
               ON e.approval_id=s.current_enrollment_id
              AND e.machine_id=s.current_machine_id AND e.state='enrolled'
             WHERE s.central_session_id=? AND s.current_machine_id=? AND s.workspace_id=?
               AND s.session_state='active' AND a.state='active'",
            $run
        )
    };
}
#[cfg(test)]
pub(super) use standing_sql;

/// The live machine-session fence: the session is active in this workspace
/// on this machine, and the machine's allowance into the workspace stands.
async fn machine_session_standing(
    host: &impl CentralStore,
    organization: &OrganizationId,
    caller: &VerifiedMcpCaller,
    session: &CentralSessionId,
    machine: &MachineId,
    run: Option<&workspace_ids::RouterRunId>,
) -> Result<Option<CallerStanding>, StoreFailure> {
    let mut args = vec![
        text_value(session),
        text_value(machine),
        text_value(&caller.workspace),
    ];
    let sql = if let Some(run) = run {
        args.extend([text_value(run), text_value(organization.as_str())]);
        standing_sql!(live_router_run!())
    } else {
        standing_sql!("")
    };
    let rows = host.read(Statement { sql, args }).await?;
    let Some((generation, attachment_generation, owner)) =
        decode_one(&rows, "actor_machine_sessions", |row| {
            Ok((
                row.counter("allowance_generation")?,
                row.counter("attachment_generation")?,
                row.parsed::<PersonId>("approved_by_person_id")?,
            ))
        })?
    else {
        return Ok(None);
    };
    if attachment_generation == 0 {
        return Err(corrupt("actor_machine_sessions.attachment_generation"));
    }
    let Some(requester) = person_requester(host, organization, &owner).await? else {
        return Ok(None);
    };
    Ok(Some(CallerStanding {
        subject: PolicySubject::Machine(machine.clone()),
        generation,
        attachment_generation: Some(attachment_generation),
        requester: Some(requester),
    }))
}
