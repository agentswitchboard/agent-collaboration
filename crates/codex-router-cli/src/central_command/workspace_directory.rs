use std::{io::Write, path::Path};

#[cfg(any(target_os = "macos", test))]
use central_person_link_client::{
    DeviceLoginInstructions, DeviceLoginProgress, PersonLinkClient,
    workspaces::{
        CallerWorkspaceMembership, CreateOrganizationWorkspaceRefusal,
        CreateOrganizationWorkspaceResult, OrganizationWorkspaceListEntry,
        OrganizationWorkspaceState,
    },
};

use super::{
    CentralCommandError,
    arguments::{LoginArguments, WorkspaceCreateArguments, WorkspacesListArguments},
};
#[cfg(not(target_os = "macos"))]
use central_person_link_client::FleetCredentialError;

#[cfg(target_os = "macos")]
use super::{login_ready_marker::announce_saved_login, person_connection::with_person_client};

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
fn open_browser_address(address: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};

    Command::new("/usr/bin/open")
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(any(target_os = "macos", test))]
fn present_login_instructions(
    instructions: &DeviceLoginInstructions,
    lifetime: std::time::Duration,
    no_browser: bool,
    over_ssh: bool,
    open_browser: impl FnOnce(&str) -> std::io::Result<()>,
    stdout: &mut impl Write,
) -> std::io::Result<()> {
    let address = instructions.verification_uri.as_str();
    writeln!(stdout, "Open this address in a browser, on any device:")?;
    writeln!(stdout, "  {address}")?;
    writeln!(stdout, "and type this code:")?;
    writeln!(stdout, "  {}", instructions.user_code)?;
    let minutes = lifetime.as_secs() / 60;
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    writeln!(
        stdout,
        "The code works for {minutes} {unit}. Waiting for your approval..."
    )?;
    stdout.flush()?;
    if !no_browser && !over_ssh {
        // Manual instructions are already visible even if the desktop is unavailable.
        let _ = open_browser(address);
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn show_login_progress(progress: DeviceLoginProgress, stderr: &mut impl Write) {
    let message = match progress {
        DeviceLoginProgress::Unavailable => {
            "Sign-in does not answer at the moment. Still trying until the code ends."
        }
        DeviceLoginProgress::Recovered => "Sign-in is answering again.",
        DeviceLoginProgress::RetryingSave => {
            "Your sign-in was approved, but the login could not be saved in the Keychain. Unlock the Keychain. Retrying until you press Ctrl-C."
        }
    };
    let _ = writeln!(stderr, "{message}").and_then(|()| stderr.flush());
}

#[cfg(any(target_os = "macos", test))]
trait PersonLoginSession {
    async fn login(
        &mut self,
        show_instructions: impl FnOnce(
            &DeviceLoginInstructions,
            std::time::Duration,
        ) -> std::io::Result<()>,
        progress: impl FnMut(DeviceLoginProgress),
    ) -> Result<(), CentralCommandError>;
}

#[cfg(any(target_os = "macos", test))]
impl PersonLoginSession for PersonLinkClient {
    async fn login(
        &mut self,
        show_instructions: impl FnOnce(
            &DeviceLoginInstructions,
            std::time::Duration,
        ) -> std::io::Result<()>,
        progress: impl FnMut(DeviceLoginProgress),
    ) -> Result<(), CentralCommandError> {
        self.login_with_progress(show_instructions, progress)
            .await?;
        Ok(())
    }
}

#[cfg(any(target_os = "macos", test))]
async fn login_with_session(
    arguments: &LoginArguments,
    session: &mut impl PersonLoginSession,
    over_ssh: bool,
    open_browser: impl FnOnce(&str) -> std::io::Result<()>,
    login_saved: impl FnOnce(),
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> Result<(), CentralCommandError> {
    session
        .login(
            |instructions, lifetime| {
                present_login_instructions(
                    instructions,
                    lifetime,
                    arguments.no_browser,
                    over_ssh,
                    open_browser,
                    stdout,
                )
            },
            |progress| show_login_progress(progress, stderr),
        )
        .await?;
    login_saved();
    writeln!(stdout, "Central login saved.")?;
    stdout.flush()?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) async fn login(
    target: &Path,
    arguments: &LoginArguments,
    stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    let over_ssh =
        std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();
    let router_root = crate::router_root_or_default(arguments.fleet.router_root.clone()).ok();
    let clock = std::sync::Arc::new(router_clock::SystemRuntimeClock::new());
    with_person_client(target, clock.clone(), async |client| {
        login_with_session(
            arguments,
            client,
            over_ssh,
            open_browser_address,
            || announce_saved_login(router_root.as_deref(), clock.as_ref()),
            stdout,
            &mut std::io::stderr(),
        )
        .await
    })
    .await
    .map_err(|error| match error {
        // Only reading the target file, before the login starts, fails this way.
        CentralCommandError::FleetTarget(target) => {
            central_person_link_client::FleetLoginError::Target(target).into()
        }
        other => other,
    })
}

#[cfg(target_os = "macos")]
pub(super) async fn run(
    target: &Path,
    arguments: &WorkspacesListArguments,
    interactive: bool,
    stdout: &mut (impl Write + Send),
) -> Result<(), CentralCommandError> {
    with_person_client(
        target,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
        async |client| loop {
            list_with_client(arguments, client, stdout).await?;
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
        },
    )
    .await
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
    workspaces: &[OrganizationWorkspaceListEntry],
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
    for (index, entry) in workspaces.iter().enumerate() {
        let workspace = &entry.workspace;
        if index > 0 {
            writeln!(stdout)?;
        }
        writeln!(stdout, "Workspace ID: {}", workspace.workspace_id)?;
        writeln!(stdout, "Name: {}", workspace.name.as_str())?;
        writeln!(stdout, "State: {}", workspace_state_label(workspace.state))?;
        writeln!(
            stdout,
            "Membership: {}",
            membership_label(entry.caller_membership)
        )?;
        if !workspace.description.as_str().is_empty() {
            writeln!(stdout, "Description: {}", workspace.description.as_str())?;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
const fn membership_label(membership: CallerWorkspaceMembership) -> &'static str {
    match membership {
        CallerWorkspaceMembership::ActiveManager => "manager",
        CallerWorkspaceMembership::ActiveOperator => "operator",
        CallerWorkspaceMembership::ActiveMember => "member",
        CallerWorkspaceMembership::JoinPending => "request to join pending",
        CallerWorkspaceMembership::NotMember => "not a member",
    }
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
    with_person_client(
        target,
        std::sync::Arc::new(router_clock::SystemRuntimeClock::new()),
        async |client| create_with_client(arguments, client, stdout).await,
    )
    .await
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
    _arguments: &LoginArguments,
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
