//! A person lists the organization's machines and sets their workspace allowances.

use crate::WorkspaceRuntime;
use crate::workspace_governance_store::workspace_access::{
    ActiveWorkspaces, discovers_all_workspaces, holds_workspace_permission,
};
use central_link_protocol::person_link_rpc::{
    ListOrganizationMachines, MACHINE_PAGE_BODY_BUDGET_BYTES, MachineAllowanceState,
    OrganizationMachine, OrganizationMachinePage, OrganizationMachinePresence,
    OrganizationMachineState, OrganizationMachineStateFilter,
    OrganizationMachineWorkspaceAllowance, SetMachineWorkspaceAllowance,
    SetMachineWorkspaceAllowanceRefusal as Refusal, SetMachineWorkspaceAllowanceResult as Answer,
};
use central_person_link::PersonSocketAttachment;
use central_storage::StoreFailure;
use fleet_identity_protocol::UnixMillis;
use fleet_machine_login::{
    MachineListFilter, MachineWorkspaceScope, OrganizationMachineRecord, PersonWorkspaceAllowance,
    policy::{DecisionTime, MachineState, WorkspaceAllowanceAnswer, WorkspaceAllowanceRefusal},
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores, workspace_decode_error::corrupt};
use fleet_signin::{
    FleetPermission,
    authorization_floor_store::{organization_guard, person_guard},
    organization_change::MachineAllowanceState as StoredAllowanceState,
    person_proof::{OrganizationFloor, PersonFloor, SECOND_FACTOR_WINDOW_SECONDS},
};
use workspace_model::ResourceName;
use workspace_model::workspace_membership::WorkspacePermission;

// The policy enforces the bound the wire's page budget is sized for.
const _: () = assert!(
    central_link_protocol::person_link_rpc::MAX_ACTIVE_ALLOWANCES_PER_MACHINE
        == fleet_machine_login::policy::MAX_ACTIVE_ALLOWANCES_PER_MACHINE
);

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The caller holds the central turn, so the page and its allowances are
    /// read from one consistent store state. A caller who cannot discover every
    /// workspace sees only machines allowed into a workspace they are an active
    /// member of, with only those allowances, chosen before the page's limit
    /// and before its body is sized (DA-R1).
    pub(super) async fn read_machine_page_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: ListOrganizationMachines,
    ) -> Result<OrganizationMachinePage, StoreFailure> {
        let filter = match request.state_filter {
            OrganizationMachineStateFilter::Active => MachineListFilter::Active,
            OrganizationMachineStateFilter::Revoked => MachineListFilter::Revoked,
            OrganizationMachineStateFilter::All => MachineListFilter::All,
        };
        let scope = if discovers_all_workspaces(|permission| connection.permits(permission)) {
            MachineWorkspaceScope::Every
        } else {
            let joined = ActiveWorkspaces::read(
                self.execution.statement_host(),
                connection.organization().as_str(),
                connection.person(),
            )
            .await?;
            MachineWorkspaceScope::Joined(
                joined
                    .after(None)
                    .map(|workspace| {
                        message_board::WorkspaceId::try_from(workspace.as_str().to_owned())
                            .map_err(|_| corrupt("workspace_members.workspace_id"))
                    })
                    .collect::<Result<_, _>>()?,
            )
        };
        let page = self
            .machine_login_service()
            .organization_machines(request.after.as_ref(), request.limit.into(), filter, &scope)
            .await?;
        let mut skipped = page.skipped;
        let mut machines = Vec::new();
        for machine in page.machines {
            let id = machine.machine_id.to_string();
            if let Some(view) = skipped.readable(&id, project_machine(machine))? {
                machines.push(view);
            }
        }
        if skipped.count() > 0 {
            self.execution
                .observe(fleet_contracts::CentralObservation::UnreadableStoredRows {
                    list: fleet_contracts::StoredList::Machines,
                    skipped,
                });
        }
        // The limit bounds machines, not their allowances: a page stops early
        // when the next machine would take its reply past the link's frame.
        // The per-machine allowance bound keeps every valid machine within
        // one page; one that is not anyway answers `CentralFault`.
        OrganizationMachinePage::fill_within(
            machines,
            page.next.is_some(),
            MACHINE_PAGE_BODY_BUDGET_BYTES,
        )
        .map_err(|_| StoreFailure::Unavailable)
    }

    /// The caller holds the central turn. The floor guards make the commit
    /// fail if the person's or organization's standing changed since admission.
    pub(super) async fn set_machine_workspace_allowance_on_person_link(
        &self,
        connection: &PersonSocketAttachment,
        request: SetMachineWorkspaceAllowance,
        now: workspace_model::Timestamp,
        organization: &OrganizationFloor,
        person: &PersonFloor,
    ) -> Result<Answer, StoreFailure> {
        let (permission, state) = match request.state {
            MachineAllowanceState::Active => {
                (FleetPermission::AllowMachine, StoredAllowanceState::Active)
            }
            MachineAllowanceState::Withdrawn => (
                FleetPermission::WithdrawMachine,
                StoredAllowanceState::Withdrawn,
            ),
        };
        if !connection.permits(permission) {
            return Ok(Answer::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        if !connection.has_fresh_second_factor(now.timestamp_millis()) {
            let within_seconds = u32::try_from(SECOND_FACTOR_WINDOW_SECONDS)
                .ok()
                .and_then(std::num::NonZeroU32::new)
                .ok_or(StoreFailure::Unavailable)?;
            return Ok(Answer::Refused {
                reason: Refusal::SecondFactorRequired { within_seconds },
            });
        }
        // D8 (Option A): letting a machine into a workspace is that
        // workspace's managers' call, checked before the change is decided or
        // a retained answer replayed. Withdrawing stays the organization's
        // emergency switch and needs no membership.
        if matches!(state, StoredAllowanceState::Active)
            && !holds_workspace_permission(
                self.execution.statement_host(),
                connection.organization().as_str(),
                &request.workspace_id,
                connection.person(),
                WorkspacePermission::ManageWorkspace,
            )
            .await?
        {
            return Ok(Answer::Refused {
                reason: Refusal::NotPermitted {},
            });
        }
        let allowance = PersonWorkspaceAllowance {
            operation: request.operation_id,
            person: connection
                .person()
                .as_str()
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("person_link.person_id"))?,
            machine_id: request.machine_id,
            workspace_id: String::from(request.workspace_id.clone())
                .try_into()
                .map_err(|_| corrupt("person_link.allowance.workspace_id"))?,
            state,
        };
        let plan = self
            .machine_login_service()
            .prepare_workspace_allowance(
                &allowance,
                DecisionTime {
                    now_ms: now.timestamp_millis(),
                },
            )
            .await?;
        let machines_changed = plan.machines_changed;
        let (answer, effects, _) = plan.into_applying();
        // Every fallible read and check the reply needs happens before the
        // commit. A failure after it would answer `CentralFault`, which tells
        // the caller nothing was changed.
        let reply = self
            .project_allowance_answer(answer, request.workspace_id)
            .await?;
        if !effects.is_empty() {
            let organization_id = connection.organization().as_str();
            let mut statements = vec![
                organization_guard(organization_id, organization)?,
                person_guard(organization_id, connection.person().as_str(), person)?,
            ];
            statements.extend(effects);
            self.apply_machine_login_write(statements, None, machines_changed)
                .await?
                .into_result()?;
        }
        Ok(reply)
    }

    /// The wire answer for a decided allowance change, read under the same
    /// turn as the decision and before its commit. The workspace id, state
    /// and time are the operation's receipt and replay unchanged; the
    /// workspace name is live display metadata, read from the directory now,
    /// so a replay after a rename carries the current name.
    async fn project_allowance_answer(
        &self,
        answer: WorkspaceAllowanceAnswer,
        workspace_id: workspace_ids::WorkspaceId,
    ) -> Result<Answer, StoreFailure> {
        Ok(match answer {
            WorkspaceAllowanceAnswer::Applied {
                state,
                updated_at_ms,
            } => Answer::Applied {
                allowance: OrganizationMachineWorkspaceAllowance {
                    workspace_name: self
                        .find_organization_workspace(&workspace_id)
                        .await?
                        .map(|workspace| resource_name(String::from(workspace.name)))
                        .transpose()?,
                    workspace_id,
                    state: match state {
                        StoredAllowanceState::Active => MachineAllowanceState::Active,
                        StoredAllowanceState::Withdrawn => MachineAllowanceState::Withdrawn,
                    },
                    updated_at_millis: millis(
                        updated_at_ms,
                        "login_machine_allowances.updated_at",
                    )?,
                },
            },
            WorkspaceAllowanceAnswer::Refused(reason) => Answer::Refused {
                reason: match reason {
                    WorkspaceAllowanceRefusal::MachineNotFound => Refusal::MachineNotFound {},
                    WorkspaceAllowanceRefusal::MachineRevoked => Refusal::MachineRevoked {},
                    WorkspaceAllowanceRefusal::WorkspaceNotFound => Refusal::WorkspaceNotFound {},
                    WorkspaceAllowanceRefusal::WorkspaceNotActive => Refusal::WorkspaceNotActive {},
                    WorkspaceAllowanceRefusal::Conflict => Refusal::Conflict {},
                    WorkspaceAllowanceRefusal::AllowanceLimitReached => {
                        Refusal::AllowanceLimitReached {}
                    }
                },
            },
        })
    }
}

fn project_machine(record: OrganizationMachineRecord) -> Result<OrganizationMachine, StoreFailure> {
    Ok(OrganizationMachine {
        machine_id: record.machine_id,
        enrollment_id: record.enrollment_id,
        enrollment_generation: record.generation,
        label: record.label.as_str().to_owned(),
        state: match record.state {
            MachineState::Enrolled => OrganizationMachineState::Active,
            MachineState::Revoked => OrganizationMachineState::Revoked,
        },
        // Run presence arrives with the machine link's run status.
        presence: OrganizationMachinePresence::Unknown {},
        allowed_workspaces: record
            .allowed_workspaces
            .into_iter()
            .map(|allowance| {
                Ok(OrganizationMachineWorkspaceAllowance {
                    workspace_id: allowance
                        .workspace_id
                        .as_str()
                        .parse()
                        .map_err(|_| corrupt("login_machine_allowances.workspace_id"))?,
                    workspace_name: allowance.workspace_name.map(resource_name).transpose()?,
                    state: MachineAllowanceState::Active,
                    updated_at_millis: millis(
                        allowance.updated_at_ms,
                        "login_machine_allowances.updated_at",
                    )?,
                })
            })
            .collect::<Result<_, StoreFailure>>()?,
        created_at_millis: millis(record.created_at_ms, "login_machines.created_at")?,
        updated_at_millis: millis(record.updated_at_ms, "login_machines.updated_at")?,
    })
}

fn resource_name(name: String) -> Result<ResourceName, StoreFailure> {
    ResourceName::try_from(name).map_err(|_| corrupt("directory_workspaces.name"))
}

fn millis(value: i64, field: &str) -> Result<UnixMillis, StoreFailure> {
    UnixMillis::try_from(value).map_err(|_| corrupt(field))
}
