//! `central machines` and `central machine allow-workspace|revoke-workspace`.
use std::io::Write;

use central_person_link_client::{
    PersonLinkClient,
    machines::{
        MAX_ACTIVE_ALLOWANCES_PER_MACHINE, MachineAllowanceState, OrganizationMachine,
        OrganizationMachinePresence, OrganizationMachineState,
        OrganizationMachineWorkspaceAllowance, SetMachineWorkspaceAllowanceRefusal,
        SetMachineWorkspaceAllowanceResult,
    },
};

use super::{
    CentralCommandError,
    arguments::{MachineAllowanceArguments, MachinesListArguments},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MachineAllowanceExit {
    #[error("Central applied the workspace allowance")]
    Applied,
    #[error("Central refused the workspace allowance")]
    Refused,
}

impl MachineAllowanceExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Applied => 0,
            Self::Refused => 3,
        }
    }
}

/// Prints every machine the filter selects, fetched page by page.
pub(super) async fn list(
    arguments: &MachinesListArguments,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    let machines = client.list_machines(arguments.state).await?;
    if arguments.json {
        serde_json::to_writer(&mut *stdout, &serde_json::json!({ "machines": machines }))?;
        writeln!(stdout)?;
    } else {
        write_machines(&machines, stdout)?;
    }
    stdout.flush()?;
    Ok(())
}

fn write_machines(
    machines: &[OrganizationMachine],
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    if machines.is_empty() {
        writeln!(stdout, "No machines.")?;
        return Ok(());
    }
    for (index, machine) in machines.iter().enumerate() {
        if index > 0 {
            writeln!(stdout)?;
        }
        writeln!(stdout, "Machine ID: {}", machine.machine_id)?;
        writeln!(stdout, "Label: {}", machine.label)?;
        writeln!(stdout, "State: {}", machine_state_label(machine.state))?;
        writeln!(
            stdout,
            "Enrollment: {} (generation {})",
            machine.enrollment_id.as_str(),
            machine.enrollment_generation
        )?;
        writeln!(stdout, "Presence: {}", presence_label(machine.presence))?;
        if machine.allowed_workspaces.is_empty() {
            writeln!(stdout, "Workspaces: none")?;
        } else {
            writeln!(stdout, "Workspaces:")?;
            for allowance in &machine.allowed_workspaces {
                writeln!(stdout, "  {}", workspace_label(allowance))?;
            }
        }
    }
    Ok(())
}

/// Moves one machine's allowance for one workspace and prints the answer.
pub(super) async fn set_allowance(
    arguments: &MachineAllowanceArguments,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<MachineAllowanceExit, CentralCommandError> {
    let target = &arguments.target;
    let result = client
        .set_machine_workspace_allowance(
            target.machine_id.clone(),
            target.workspace_id.clone(),
            arguments.state,
        )
        .await?;
    let status = match &result {
        SetMachineWorkspaceAllowanceResult::Applied { .. } => MachineAllowanceExit::Applied,
        SetMachineWorkspaceAllowanceResult::Refused { .. } => MachineAllowanceExit::Refused,
    };
    if target.json {
        serde_json::to_writer(&mut *stdout, &result)?;
        writeln!(stdout)?;
    } else {
        match &result {
            SetMachineWorkspaceAllowanceResult::Applied { allowance } => {
                let workspace = workspace_label(allowance);
                match allowance.state {
                    MachineAllowanceState::Active => writeln!(
                        stdout,
                        "Machine {} may use workspace {workspace}.",
                        target.machine_id
                    )?,
                    MachineAllowanceState::Withdrawn => writeln!(
                        stdout,
                        "Machine {} may no longer use workspace {workspace}.",
                        target.machine_id
                    )?,
                }
            }
            SetMachineWorkspaceAllowanceResult::Refused { reason } => {
                writeln!(
                    stdout,
                    "Central refused the workspace allowance: {}.",
                    refusal_text(*reason)
                )?;
            }
        }
    }
    stdout.flush()?;
    Ok(status)
}

fn workspace_label(allowance: &OrganizationMachineWorkspaceAllowance) -> String {
    match &allowance.workspace_name {
        Some(name) => format!("{} ({})", name.as_str(), allowance.workspace_id),
        None => allowance.workspace_id.to_string(),
    }
}

const fn machine_state_label(state: OrganizationMachineState) -> &'static str {
    match state {
        OrganizationMachineState::Active => "active",
        OrganizationMachineState::Revoked => "revoked",
    }
}

const fn presence_label(presence: OrganizationMachinePresence) -> &'static str {
    match presence {
        OrganizationMachinePresence::Connected { .. } => "connected",
        OrganizationMachinePresence::Offline { .. } => "offline",
        OrganizationMachinePresence::Unknown {} => "unknown",
    }
}

fn refusal_text(reason: SetMachineWorkspaceAllowanceRefusal) -> String {
    match reason {
        SetMachineWorkspaceAllowanceRefusal::NotPermitted {} => "not permitted".to_owned(),
        SetMachineWorkspaceAllowanceRefusal::SecondFactorRequired { within_seconds } => {
            format!("recent second-factor sign-in required (within {within_seconds} seconds)")
        }
        SetMachineWorkspaceAllowanceRefusal::MachineNotFound {} => {
            "no such machine in this organization".to_owned()
        }
        SetMachineWorkspaceAllowanceRefusal::MachineRevoked {} => {
            "the machine's enrollment is revoked".to_owned()
        }
        SetMachineWorkspaceAllowanceRefusal::WorkspaceNotFound {} => {
            "no such workspace in this organization".to_owned()
        }
        SetMachineWorkspaceAllowanceRefusal::WorkspaceNotActive {} => {
            "the workspace is not active".to_owned()
        }
        SetMachineWorkspaceAllowanceRefusal::Conflict {} => {
            "operation ID conflicts with a previous request".to_owned()
        }
        SetMachineWorkspaceAllowanceRefusal::AllowanceLimitReached {} => format!(
            "the machine already uses {MAX_ACTIVE_ALLOWANCES_PER_MACHINE} workspaces; \
             revoke one before allowing another"
        ),
    }
}

#[cfg(test)]
#[path = "machines_test.rs"]
mod tests;
