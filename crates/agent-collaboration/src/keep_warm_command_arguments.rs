#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Argument definitions for `agent-collaboration keep-warm ...`.
use clap::{Parser, Subcommand, ValueEnum};
use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, HarnessKind, KeepWarmClearArguments, KeepWarmEffectiveArguments,
    KeepWarmListArguments, KeepWarmScopeKindArg, KeepWarmSetArguments, KeepWarmToolRefusal,
    MachineId, OrganizationId, WorkspaceId,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "keep-warm",
    about = "Manage Central D99 prompt-cache keep-warm overrides"
)]
pub(crate) struct KeepWarmArguments {
    #[command(subcommand)]
    pub(crate) operation: KeepWarmSubcommand,
    #[arg(long, global = true)]
    pub(crate) service_directory: Option<PathBuf>,
    #[arg(long, global = true)]
    pub(crate) json: bool,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ScopeArg {
    Org,
    Workspace,
    Machine,
    Session,
}

impl From<ScopeArg> for KeepWarmScopeKindArg {
    fn from(value: ScopeArg) -> Self {
        match value {
            ScopeArg::Org => Self::Org,
            ScopeArg::Workspace => Self::Workspace,
            ScopeArg::Machine => Self::Machine,
            ScopeArg::Session => Self::Session,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum HarnessArg {
    Claude,
    Codex,
    Cursor,
}

impl From<HarnessArg> for HarnessKind {
    fn from(value: HarnessArg) -> Self {
        match value {
            HarnessArg::Claude => Self::Claude,
            HarnessArg::Codex => Self::Codex,
            HarnessArg::Cursor => Self::Cursor,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum KeepWarmSubcommand {
    /// Set or update a keep-warm override for a scope and harness.
    Set {
        #[arg(long)]
        scope: ScopeArg,
        #[arg(long)]
        scope_id: Option<String>,
        #[arg(long)]
        harness: HarnessArg,
        #[arg(long, conflicts_with_all = ["every_minutes", "for_hours"])]
        disabled: bool,
        #[arg(long)]
        every_minutes: Option<u16>,
        #[arg(long)]
        for_hours: Option<u16>,
    },
    /// Clear a stored keep-warm override.
    Clear {
        #[arg(long)]
        scope: ScopeArg,
        #[arg(long)]
        scope_id: Option<String>,
        #[arg(long)]
        harness: HarnessArg,
    },
    /// List stored keep-warm overrides.
    List {
        #[arg(long)]
        after_scope: Option<ScopeArg>,
        #[arg(long)]
        after_scope_id: Option<String>,
        #[arg(long)]
        after_harness: Option<HarnessArg>,
        #[arg(long)]
        limit: Option<u16>,
    },
    /// Resolve the effective keep-warm policy for a session.
    Effective {
        #[arg(long)]
        organization_id: Option<String>,
        #[arg(long)]
        workspace_id: String,
        #[arg(long)]
        machine_id: Option<String>,
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        harness: HarnessArg,
    },
}

pub(crate) enum KeepWarmCall {
    Set(KeepWarmSetArguments),
    Clear(KeepWarmClearArguments),
    List(KeepWarmListArguments),
    Effective(KeepWarmEffectiveArguments),
}

impl KeepWarmSubcommand {
    pub(crate) fn prepare(self) -> Result<KeepWarmCall, KeepWarmToolRefusal> {
        match self {
            Self::Set {
                scope,
                scope_id,
                harness,
                disabled,
                every_minutes,
                for_hours,
            } => {
                let args = KeepWarmSetArguments {
                    scope: scope.into(),
                    scope_id,
                    harness: harness.into(),
                    enabled: !disabled,
                    every_minutes,
                    for_hours,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Set(args))
            }
            Self::Clear {
                scope,
                scope_id,
                harness,
            } => {
                let args = KeepWarmClearArguments {
                    scope: scope.into(),
                    scope_id,
                    harness: harness.into(),
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Clear(args))
            }
            Self::List {
                after_scope,
                after_scope_id,
                after_harness,
                limit,
            } => {
                let args = KeepWarmListArguments {
                    after_scope: after_scope.map(Into::into),
                    after_scope_id,
                    after_harness: after_harness.map(Into::into),
                    limit,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::List(args))
            }
            Self::Effective {
                organization_id,
                workspace_id,
                machine_id,
                session_id,
                harness,
            } => {
                let organization_id = organization_id
                    .map(OrganizationId::try_from)
                    .transpose()
                    .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                        detail: "invalid --organization-id".to_owned(),
                    })?;
                let workspace_id: WorkspaceId =
                    workspace_id
                        .parse()
                        .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                            detail: "invalid --workspace-id".to_owned(),
                        })?;
                let machine_id = machine_id
                    .map(|id| id.parse::<MachineId>())
                    .transpose()
                    .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
                        detail: "invalid --machine-id".to_owned(),
                    })?;
                let session_id = CentralSessionId::try_from(session_id).map_err(|_| {
                    KeepWarmToolRefusal::InvalidArguments {
                        detail: "invalid --session-id".to_owned(),
                    }
                })?;
                Ok(KeepWarmCall::Effective(KeepWarmEffectiveArguments {
                    organization_id,
                    workspace_id,
                    machine_id,
                    session_id,
                    harness: harness.into(),
                }))
            }
        }
    }
}
