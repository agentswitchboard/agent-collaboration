mod approvals;
mod arguments;
mod bots;
mod collaborations;
mod engine;
#[cfg(any(target_os = "macos", test))]
mod login_ready_marker;
mod machines;
mod person_connection;
#[path = "person/person_management.rs"]
mod person_management;
#[cfg(test)]
mod real_central_fixture_test;
mod root_lock;
mod serve_configuration;
mod workspace_directory;
mod workspace_members;

pub use approvals::ApprovalExit;
pub(crate) use arguments::CentralCommand;
pub use bots::BotExit;
use collaboration_central_tokio::TokioWorkspaceServer;
pub use collaborations::CollaborationExit;
pub use engine::EngineRepairExit;
pub use machines::{MachineAllowanceExit, MachineRemoveExit};
pub use person_management::ManagementExit;
use std::{io::Write, sync::Arc};
pub use workspace_directory::WorkspaceCreateExit;
pub use workspace_members::WorkspaceMembershipExit;

#[derive(Debug, thiserror::Error)]
pub enum CentralCommandError {
    #[error("{0}")]
    Arguments(String),
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("central local operation failed")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Server(#[from] collaboration_central_tokio::TokioWorkspaceServerError),
    #[error(transparent)]
    ServeConfiguration(#[from] serve_configuration::ServeConfigurationError),
    #[error(transparent)]
    TicketSigningKey(#[from] collaboration_central_tokio::KekFileError),
    #[error("central local task failed")]
    LocalTask,
    #[error(transparent)]
    FleetTarget(#[from] central_person_link_client::FleetTargetError),
    #[error(transparent)]
    PersonLink(#[from] central_person_link_client::PersonLinkError),
    #[error(transparent)]
    PersonLogin(#[from] central_person_link_client::FleetLoginError),
    #[error("central commands require async dispatch")]
    AsyncDispatchRequired,
    #[error("could not allocate a decide operation ID")]
    OperationId,
    #[error(transparent)]
    ApprovalNotSent(#[from] central_person_link_client::approvals::ApprovalNotSent),
    #[error("Decision was not sent: {0}")]
    DecisionPreparation(#[source] Box<CentralCommandError>),
    #[error("could not render a Central reply as JSON")]
    ApprovalJson(#[from] serde_json::Error),
    #[error(
        "no Central target file found; pass --target <FILE> or save a target at {} (also checked {})",
        preferred.display(),
        fallback.display()
    )]
    MissingDefaultTarget {
        preferred: std::path::PathBuf,
        fallback: std::path::PathBuf,
    },
    #[error("could not resolve default Central target: {0}")]
    TargetResolution(String),
    #[error("HOME must be set: the Central login refresh lock lives under it")]
    MissingHome,
    #[error("{0}")]
    ApprovalOutcome(ApprovalExit),
    #[error("{0}")]
    WorkspaceOutcome(WorkspaceCreateExit),
    #[error("{0}")]
    MachineAllowanceOutcome(MachineAllowanceExit),
    #[error("{0}")]
    MachineRemoveOutcome(MachineRemoveExit),
    #[error("{0}")]
    EngineRepairOutcome(EngineRepairExit),
    #[error("{0}")]
    ManagementOutcome(ManagementExit),
    #[error("{0}")]
    CollaborationOutcome(CollaborationExit),
    #[error("{0}")]
    BotOutcome(BotExit),
    #[error("{0}")]
    MembershipOutcome(WorkspaceMembershipExit),
}

impl CentralCommandError {
    fn before_decide(error: Self) -> Self {
        Self::DecisionPreparation(Box::new(error))
    }

    /// The process exit code of a Central command that ran and answered
    /// something other than success; `None` for every other failure.
    pub(crate) fn outcome_exit_code(&self) -> Option<i32> {
        match self {
            Self::ApprovalOutcome(status) => Some(status.code()),
            Self::WorkspaceOutcome(status) => Some(status.code()),
            Self::MachineRemoveOutcome(status) => Some(status.code()),
            Self::ManagementOutcome(status) => Some(status.code()),
            Self::EngineRepairOutcome(status) => Some(status.code()),
            Self::MachineAllowanceOutcome(status) => Some(status.code()),
            Self::CollaborationOutcome(status) => Some(status.code()),
            Self::BotOutcome(status) => Some(status.code()),
            Self::MembershipOutcome(status) => Some(status.code()),
            _ => None,
        }
    }
}

pub(crate) async fn run_central_command(
    command: CentralCommand,
    interactive: bool,
    stdout: &mut (impl Write + Send),
    stderr: &mut impl Write,
) -> Result<(), CentralCommandError> {
    match command {
        CentralCommand::Help(help) => stdout.write_all(help.as_bytes())?,
        CentralCommand::Login(arguments) => {
            let target = arguments.fleet.resolve_target()?;
            workspace_directory::login(&target, &arguments, stdout).await?;
        }
        CentralCommand::Workspaces(arguments) => {
            let target = arguments.fleet.resolve_target()?;
            workspace_directory::run(&target, &arguments, interactive, stdout).await?;
        }
        CentralCommand::Workspace(arguments::WorkspaceCommand::Create(arguments)) => {
            let target = arguments.fleet.resolve_target()?;
            let status = workspace_directory::create(&target, &arguments, stdout).await?;
            if status != WorkspaceCreateExit::Created {
                return Err(CentralCommandError::WorkspaceOutcome(status));
            }
        }
        CentralCommand::Workspace(arguments::WorkspaceCommand::Membership(command)) => {
            let target = command.fleet().resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status =
                person_connection::with_person_client(&target, clock.clone(), async |client| {
                    workspace_members::run(command, client, clock.as_ref(), stdout).await
                })
                .await?;
            if status != WorkspaceMembershipExit::Done {
                return Err(CentralCommandError::MembershipOutcome(status));
            }
        }
        CentralCommand::Management(command) => {
            let target = command.fleet().resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let client = person_connection::build_person_client(&target, clock).await?;
            let status = person_management::run(command, &client, stdout).await?;
            if status != ManagementExit::Success {
                return Err(CentralCommandError::ManagementOutcome(status));
            }
        }
        CentralCommand::Engine(command) => {
            let target = command.fleet().resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status = person_connection::with_person_client(&target, clock, async |client| {
                engine::run(command, client, stdout).await
            })
            .await?;
            if status != EngineRepairExit::Success {
                return Err(CentralCommandError::EngineRepairOutcome(status));
            }
        }
        CentralCommand::MachineRemove(arguments) => {
            let target = arguments.fleet.resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status = person_connection::with_person_client(&target, clock, async |client| {
                machines::remove(arguments, client, stdout).await
            })
            .await?;
            if status != MachineRemoveExit::Ended {
                return Err(CentralCommandError::MachineRemoveOutcome(status));
            }
        }
        CentralCommand::Machines(arguments) => {
            let target = arguments.fleet.resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            person_connection::with_person_client(&target, clock, async |client| {
                machines::list(&arguments, client, stdout).await
            })
            .await?;
        }
        CentralCommand::Machine(arguments) => {
            let target = arguments.target.fleet.resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status = person_connection::with_person_client(&target, clock, async |client| {
                machines::set_allowance(&arguments, client, stdout).await
            })
            .await?;
            if status != MachineAllowanceExit::Applied {
                return Err(CentralCommandError::MachineAllowanceOutcome(status));
            }
        }
        CentralCommand::Approvals(command) => {
            let target = command.fleet().resolve_target().map_err(|error| {
                if matches!(command, arguments::ApprovalCommand::Decide(_)) {
                    CentralCommandError::before_decide(error)
                } else {
                    error
                }
            })?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let client = person_connection::build_person_client(&target, clock.clone())
                .await
                .map_err(|error| {
                    if matches!(command, arguments::ApprovalCommand::Decide(_)) {
                        CentralCommandError::before_decide(error)
                    } else {
                        error
                    }
                })?;
            let status = person_connection::with_drained_person_client(
                client,
                clock.as_ref(),
                async |client| {
                    approvals::run(command, &target, client, clock.as_ref(), stdout, stderr).await
                },
            )
            .await?;
            if status != ApprovalExit::Success {
                return Err(CentralCommandError::ApprovalOutcome(status));
            }
        }
        CentralCommand::Collaboration(command) => {
            let target = command.fleet().resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status =
                person_connection::with_person_client(&target, clock.clone(), async |client| {
                    collaborations::run(command, client, clock.as_ref(), stdout).await
                })
                .await?;
            if status != CollaborationExit::Done {
                return Err(CentralCommandError::CollaborationOutcome(status));
            }
        }
        CentralCommand::Bot(command) => {
            let target = command.fleet().resolve_target()?;
            let clock = Arc::new(router_clock::SystemRuntimeClock::new());
            let status =
                person_connection::with_person_client(&target, clock.clone(), async |client| {
                    bots::run(command, client, clock.as_ref(), stdout).await
                })
                .await?;
            if status != BotExit::Done {
                return Err(CentralCommandError::BotOutcome(status));
            }
        }
        CentralCommand::Serve(arguments) => {
            let (config, ticket_keys, _root_lock) = tokio::task::spawn_blocking(move || {
                let config = serve_configuration::ServeConfiguration::read(&arguments.config)?;
                let ticket_keys = config.ticket_keys()?;
                let root_lock = root_lock::lock_root(&config.root)?;
                Ok::<_, CentralCommandError>((config, ticket_keys, root_lock))
            })
            .await
            .map_err(|_| CentralCommandError::LocalTask)??;
            let mut terminate =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            let server = TokioWorkspaceServer::start(
                &config.root,
                config.listen,
                config.sign_in,
                Arc::new(router_clock::SystemRuntimeClock::new()),
                nix::unistd::geteuid().as_raw(),
                ticket_keys,
            )
            .await?;
            let running = async {
                writeln!(
                    stdout,
                    "central listening: http://{} (private sign-in socket {})",
                    server.address(),
                    server.sign_in_socket().display(),
                )?;
                stdout.flush()?;
                tokio::select! {
                    result = tokio::signal::ctrl_c() => result?,
                    _ = terminate.recv() => {}
                }
                Ok::<_, CentralCommandError>(())
            }
            .await;
            let shutdown = server.shutdown().await;
            running?;
            shutdown?;
            writeln!(stdout, "central stopped")?;
        }
    }
    Ok(())
}
