//! The command-line form of a project's or an issue's status: `backlog`, `open`, `on-hold` or
//! `closed`, sent to Central as its own wire name.
use collaboration_client::switchboard_workspace_ports::workspace_write_tools::WorkStatus;

/// Parses one `--status` value.
pub(crate) fn parse_work_status(value: &str) -> Result<WorkStatus, String> {
    match value {
        "backlog" => Ok(WorkStatus::Backlog),
        "open" => Ok(WorkStatus::Open),
        "on-hold" => Ok(WorkStatus::OnHold),
        "closed" => Ok(WorkStatus::Closed),
        other => Err(format!(
            "{other} is not a status: use backlog, open, on-hold or closed"
        )),
    }
}
