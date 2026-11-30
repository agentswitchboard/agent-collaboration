use std::{io::Write, path::Path};

#[cfg(any(target_os = "macos", test))]
use central_person_link_client::{
    PersonLinkClient,
    workspaces::{
        CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult,
        OrganizationWorkspace, OrganizationWorkspaceState,
    },
};

use super::{
    CentralCommandError,
    arguments::{WorkspaceCreateArguments, WorkspacesListArguments},
};
#[cfg(not(target_os = "macos"))]
use central_person_link_client::FleetCredentialError;

#[cfg(target_os = "macos")]
use super::person_connection::build_person_client;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorkspaceCreateExit {
    #[error("Central workspace creation completed")]
    Created,
    #[error("Central refused workspace creation")]
    Refused,
}

impl WorkspaceCreateExit {
    pub const fn code(self) -> i32 {
        match self {
            Self::Created => 0,
            Self::Refused => 3,
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) async fn login(
    target: &Path,
    stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    build_person_client(
        target,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
    )
    .await?
    .login(|address| {
        writeln!(stdout, "Open this address in your browser to sign in:")?;
        writeln!(stdout, "{address}")?;
        stdout.flush()
    })
    .await?;
    writeln!(stdout, "Central login saved.")?;
    stdout.flush()?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) async fn run(
    target: &Path,
    arguments: &WorkspacesListArguments,
    interactive: bool,
    stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    let mut client = build_person_client(
        target,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
    )
    .await?;
    loop {
        list_with_client(arguments, &mut client, stdout).await?;
        if !arguments.watch || !interactive {
            return Ok(());
        }

        writeln!(stdout, "Press Return to refresh or Ctrl-D to exit.")?;
        stdout.flush()?;
        let bytes_read =
            tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()))
                .await
                .map_err(|_| CentralCommandError::LocalTask)??;
        if bytes_read == 0 {
            return Ok(());
        }
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) async fn list_with_client(
    arguments: &WorkspacesListArguments,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    let workspaces = client.list_workspaces().await?;
    write_workspaces(&workspaces, arguments.json, stdout)?;
    stdout.flush()?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn write_workspaces(
    workspaces: &[OrganizationWorkspace],
    json: bool,
    stdout: &mut impl Write,
) -> Result<(), CentralCommandError> {
    if json {
        serde_json::to_writer(
            &mut *stdout,
            &serde_json::json!({ "workspaces": workspaces }),
        )?;
        writeln!(stdout)?;
        return Ok(());
    }
    if workspaces.is_empty() {
        writeln!(stdout, "No workspaces.")?;
        return Ok(());
    }
    for (index, workspace) in workspaces.iter().enumerate() {
        if index > 0 {
            writeln!(stdout)?;
        }
        writeln!(stdout, "Workspace ID: {}", workspace.workspace_id)?;
        writeln!(stdout, "Name: {}", workspace.name.as_str())?;
        writeln!(stdout, "State: {}", workspace_state_label(workspace.state))?;
        if !workspace.description.as_str().is_empty() {
            writeln!(stdout, "Description: {}", workspace.description.as_str())?;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
const fn workspace_state_label(state: OrganizationWorkspaceState) -> &'static str {
    match state {
        OrganizationWorkspaceState::Active => "active",
        OrganizationWorkspaceState::Archiving => "archiving",
        OrganizationWorkspaceState::Archived => "archived",
    }
}

#[cfg(target_os = "macos")]
pub(super) async fn create(
    target: &Path,
    arguments: &WorkspaceCreateArguments,
    stdout: &mut (impl Write + Send),
) -> Result<WorkspaceCreateExit, CentralCommandError> {
    let mut client = build_person_client(
        target,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
    )
    .await?;
    create_with_client(arguments, &mut client, stdout).await
}

#[cfg(any(target_os = "macos", test))]
pub(super) async fn create_with_client(
    arguments: &WorkspaceCreateArguments,
    client: &mut PersonLinkClient,
    stdout: &mut impl Write,
) -> Result<WorkspaceCreateExit, CentralCommandError> {
    let result = client
        .create_workspace(arguments.name.clone(), arguments.description.clone())
        .await?;
    let status = match &result {
        CreateOrganizationWorkspaceResult::Created { .. } => WorkspaceCreateExit::Created,
        CreateOrganizationWorkspaceResult::Refused { .. } => WorkspaceCreateExit::Refused,
    };
    if arguments.json {
        serde_json::to_writer(&mut *stdout, &result)?;
        writeln!(stdout)?;
    } else {
        match &result {
            CreateOrganizationWorkspaceResult::Created { workspace } => {
                let state = workspace_state_label(workspace.state);
                writeln!(stdout, "Created workspace: {}", workspace.name.as_str())?;
                writeln!(stdout, "Workspace ID: {}", workspace.workspace_id)?;
                writeln!(stdout, "State: {state}")?;
                if !workspace.description.as_str().is_empty() {
                    writeln!(stdout, "Description: {}", workspace.description.as_str())?;
                }
            }
            CreateOrganizationWorkspaceResult::Refused { reason } => {
                writeln!(stdout, "{}", workspace_refusal_text(*reason))?;
            }
        }
    }
    stdout.flush()?;
    Ok(status)
}

#[cfg(any(target_os = "macos", test))]
fn workspace_refusal_text(reason: CreateOrganizationWorkspaceRefusal) -> String {
    match reason {
        CreateOrganizationWorkspaceRefusal::NotPermitted {} => {
            "Central refused workspace creation: not permitted.".to_owned()
        }
        CreateOrganizationWorkspaceRefusal::SecondFactorRequired { within_seconds } => format!(
            "Central refused workspace creation: recent second-factor sign-in required (within {within_seconds} seconds)."
        ),
        CreateOrganizationWorkspaceRefusal::NameInUse {} => {
            "Central refused workspace creation: workspace name is already in use.".to_owned()
        }
        CreateOrganizationWorkspaceRefusal::Conflict {} => {
            "Central refused workspace creation: operation ID conflicts with a previous request."
                .to_owned()
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn login(
    _target: &Path,
    _stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    std::future::ready(Err(central_person_link_client::FleetLoginError::from(
        FleetCredentialError::UnsupportedPlatform,
    )
    .into()))
    .await
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn run(
    _target: &Path,
    _arguments: &WorkspacesListArguments,
    _interactive: bool,
    _stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    std::future::ready(Err(central_person_link_client::PersonLinkError::from(
        FleetCredentialError::UnsupportedPlatform,
    )
    .into()))
    .await
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn create(
    _target: &Path,
    _arguments: &WorkspaceCreateArguments,
    _stdout: &mut (impl Write + Send),
) -> Result<WorkspaceCreateExit, CentralCommandError> {
    std::future::ready(Err(central_person_link_client::PersonLinkError::from(
        FleetCredentialError::UnsupportedPlatform,
    )
    .into()))
    .await
}

#[cfg(test)]
#[path = "workspace_directory_test.rs"]
mod tests;
