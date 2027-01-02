#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Argument definitions for `agent-collaboration keep-warm ...`.
use clap::{Parser, Subcommand, ValueEnum};
use collaboration_client::switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, HarnessKind, KEEP_WARM_PAGE_MAX, KeepWarmClearArguments,
    KeepWarmEffectiveArguments, KeepWarmListArguments, KeepWarmOverrideKeyWire,
    KeepWarmPolicyInput, KeepWarmScopeInput, KeepWarmScopeWire, KeepWarmSetArguments,
    KeepWarmToggleArguments, KeepWarmToolRefusal, MachineId, OrganizationId, SessionId,
    WorkspaceId, normalize_model_argument,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "keep-warm",
    about = "Manage Central prompt-cache keep-warm overrides and this session's own keep-warm"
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

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum HarnessArg {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

impl From<HarnessArg> for HarnessKind {
    fn from(value: HarnessArg) -> Self {
        match value {
            HarnessArg::Claude => Self::Claude,
            HarnessArg::Codex => Self::Codex,
            HarnessArg::Cursor => Self::Cursor,
            HarnessArg::Antigravity => Self::Antigravity,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum ToggleArg {
    On,
    Off,
}

#[derive(Subcommand)]
pub(crate) enum KeepWarmSubcommand {
    /// Set or update a keep-warm override for a scope, harness and optional model.
    Set {
        #[arg(long)]
        scope: ScopeArg,
        #[arg(long)]
        scope_id: Option<String>,
        #[arg(long)]
        harness: HarnessArg,
        /// One model the override is specific to (org, workspace or machine scope).
        #[arg(long)]
        model: Option<String>,
        #[arg(long, conflicts_with_all = ["every_minutes", "max_pings"])]
        disabled: bool,
        #[arg(long)]
        every_minutes: Option<u16>,
        #[arg(long, alias = "pings")]
        max_pings: Option<u16>,
    },
    /// Clear a stored keep-warm override.
    Clear {
        #[arg(long)]
        scope: ScopeArg,
        #[arg(long)]
        scope_id: Option<String>,
        #[arg(long)]
        harness: HarnessArg,
        #[arg(long)]
        model: Option<String>,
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
        after_model: Option<String>,
        #[arg(long)]
        limit: Option<u16>,
    },
    /// Resolve the effective keep-warm policy for a registered session.
    Effective {
        #[arg(long, alias = "session")]
        session_id: String,
        /// Resolve as if the session runs this model.
        #[arg(long)]
        model: Option<String>,
    },
    /// Turn keep-warm on or off for the calling session itself.
    Toggle {
        #[arg(value_enum)]
        state: ToggleArg,
        /// The model this session runs; omitted, the Router names the one it
        /// last saw confirmed.
        #[arg(long)]
        model: Option<String>,
    },
}

pub(crate) enum KeepWarmCall {
    Set(KeepWarmSetArguments),
    Clear(KeepWarmClearArguments),
    List(KeepWarmListArguments),
    Effective(KeepWarmEffectiveArguments),
    Toggle(KeepWarmToggleArguments),
}

impl KeepWarmCall {
    pub(crate) const fn is_write(&self) -> bool {
        matches!(self, Self::Set(_) | Self::Clear(_) | Self::Toggle(_))
    }
}

impl KeepWarmSubcommand {
    pub(crate) fn prepare(
        self,
        caller_session_id: SessionId,
    ) -> Result<KeepWarmCall, KeepWarmToolRefusal> {
        match self {
            Self::Set {
                scope,
                scope_id,
                harness,
                model,
                disabled,
                every_minutes,
                max_pings,
            } => {
                let scope = parse_scope_input(scope, scope_id)?;
                let policy = match (disabled, every_minutes, max_pings) {
                    (true, None, None) => KeepWarmPolicyInput::Disabled {},
                    (true, _, _) => {
                        return Err(KeepWarmToolRefusal::InvalidArguments {
                            detail:
                                "--disabled cannot be combined with --every-minutes or --max-pings"
                                    .to_owned(),
                        });
                    }
                    (false, Some(every_minutes), Some(max_pings)) => KeepWarmPolicyInput::Enabled {
                        every_minutes,
                        max_pings,
                    },
                    (false, _, _) => {
                        return Err(KeepWarmToolRefusal::InvalidArguments {
                            detail: "enabled override requires both --every-minutes and --max-pings (or pass --disabled)"
                                .to_owned(),
                        });
                    }
                };
                let args = KeepWarmSetArguments {
                    caller_session_id,
                    scope,
                    harness: harness.into(),
                    model,
                    policy,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Set(args))
            }
            Self::Clear {
                scope,
                scope_id,
                harness,
                model,
            } => {
                let args = KeepWarmClearArguments {
                    caller_session_id,
                    scope: parse_scope_input(scope, scope_id)?,
                    harness: harness.into(),
                    model,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Clear(args))
            }
            Self::List {
                after_scope,
                after_scope_id,
                after_harness,
                after_model,
                limit,
            } => {
                if let Some(limit) = limit
                    && !(1..=KEEP_WARM_PAGE_MAX).contains(&limit)
                {
                    return Err(KeepWarmToolRefusal::InvalidArguments {
                        detail: format!("--limit must be between 1 and {KEEP_WARM_PAGE_MAX}"),
                    });
                }
                let after = match (after_scope, after_scope_id, after_harness) {
                    (None, None, None) if after_model.is_none() => None,
                    (Some(scope), Some(id), Some(harness)) => Some(KeepWarmOverrideKeyWire {
                        scope: parse_scope_wire(scope, id)?,
                        harness: harness.into(),
                        model: normalize_model_argument(after_model)?,
                    }),
                    _ => {
                        return Err(KeepWarmToolRefusal::InvalidArguments {
                            detail: "--after-scope, --after-scope-id, and --after-harness must all be set together (with an optional --after-model)"
                                .to_owned(),
                        });
                    }
                };
                let args = KeepWarmListArguments {
                    caller_session_id,
                    after,
                    limit,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::List(args))
            }
            Self::Effective { session_id, model } => {
                let args = KeepWarmEffectiveArguments {
                    caller_session_id,
                    session_id: session_id.parse().map_err(|_| {
                        KeepWarmToolRefusal::InvalidArguments {
                            detail: "invalid session id".to_owned(),
                        }
                    })?,
                    model,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Effective(args))
            }
            Self::Toggle { state, model } => {
                let args = KeepWarmToggleArguments {
                    caller_session_id,
                    enabled: matches!(state, ToggleArg::On),
                    model,
                };
                args.clone().into_request()?;
                Ok(KeepWarmCall::Toggle(args))
            }
        }
    }
}

fn parse_scope_input(
    kind: ScopeArg,
    id: Option<String>,
) -> Result<KeepWarmScopeInput, KeepWarmToolRefusal> {
    match kind {
        ScopeArg::Org => Ok(KeepWarmScopeInput::Org {
            id: id.map(parse_org_id).transpose()?,
        }),
        ScopeArg::Workspace => {
            let raw = id.ok_or_else(|| KeepWarmToolRefusal::InvalidArguments {
                detail: "--scope workspace requires --scope-id <WORKSPACE_ID>".to_owned(),
            })?;
            Ok(KeepWarmScopeInput::Workspace {
                id: parse_workspace_id(raw)?,
            })
        }
        ScopeArg::Machine => Ok(KeepWarmScopeInput::Machine {
            id: id.map(parse_machine_id).transpose()?,
        }),
        ScopeArg::Session => {
            let raw = id.ok_or_else(|| KeepWarmToolRefusal::InvalidArguments {
                detail: "--scope session requires --scope-id <CENTRAL_SESSION_ID>".to_owned(),
            })?;
            Ok(KeepWarmScopeInput::Session {
                id: parse_session_id(raw)?,
            })
        }
    }
}

fn parse_scope_wire(kind: ScopeArg, raw: String) -> Result<KeepWarmScopeWire, KeepWarmToolRefusal> {
    match kind {
        ScopeArg::Org => Ok(KeepWarmScopeWire::Org {
            id: parse_org_id(raw)?,
        }),
        ScopeArg::Workspace => Ok(KeepWarmScopeWire::Workspace {
            id: parse_workspace_id(raw)?,
        }),
        ScopeArg::Machine => Ok(KeepWarmScopeWire::Machine {
            id: parse_machine_id(raw)?,
        }),
        ScopeArg::Session => Ok(KeepWarmScopeWire::Session {
            id: parse_session_id(raw)?,
        }),
    }
}

fn parse_org_id(raw: String) -> Result<OrganizationId, KeepWarmToolRefusal> {
    OrganizationId::try_from(raw).map_err(|_| KeepWarmToolRefusal::InvalidArguments {
        detail: "organization id must be a canonical UUIDv7".to_owned(),
    })
}

fn parse_workspace_id(raw: String) -> Result<WorkspaceId, KeepWarmToolRefusal> {
    raw.parse()
        .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
            detail: "workspace id must be a canonical UUIDv7".to_owned(),
        })
}

fn parse_machine_id(raw: String) -> Result<MachineId, KeepWarmToolRefusal> {
    raw.parse()
        .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
            detail: "machine id must be a canonical UUIDv7".to_owned(),
        })
}

fn parse_session_id(raw: String) -> Result<CentralSessionId, KeepWarmToolRefusal> {
    raw.parse()
        .map_err(|_| KeepWarmToolRefusal::InvalidArguments {
            detail: "session id must be a canonical UUIDv7".to_owned(),
        })
}
