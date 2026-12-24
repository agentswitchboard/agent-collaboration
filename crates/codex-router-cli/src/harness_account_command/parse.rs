#![deny(clippy::wildcard_enum_match_arm)]
use clap::{Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf};
use switchboard_account_contracts::{AccountProfileId, CreditUsagePolicy};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum HarnessAccountCommand {
    Help(String),
    Run(Arguments),
}

#[derive(Clone, Debug, Eq, PartialEq, Parser)]
#[command(name = "codex-router harness-account")]
pub(crate) struct Arguments {
    #[arg(long, global = true)]
    pub router_root: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub action: Action,
}
#[derive(Clone, Debug, Eq, PartialEq, Subcommand)]
pub(crate) enum Action {
    #[command(subcommand)]
    Codex(Codex),
    /// Set whether Switchboard can use paid credits when included quota runs out.
    CreditPolicy {
        #[arg(value_parser=profile_id)]
        profile: AccountProfileId,
        #[arg(value_parser=credit_policy, value_name="allow|disallow")]
        value: CreditUsagePolicy,
    },
    /// Set a weekly reserve in basis points (0..=1500), or clear it.
    Floor {
        #[arg(value_parser=profile_id)]
        profile: AccountProfileId,
        #[arg(value_parser=super::floor::parse_floor,allow_negative_numbers=true)]
        value: super::floor::Floor,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Subcommand)]
pub(crate) enum Codex {
    List,
    Add {
        #[arg(long)]
        label: String,
        #[arg(long,required_unless_present="organization_id",conflicts_with_all=["organization_id","workspace_id"])]
        owner_person_id: Option<String>,
        #[arg(long, requires = "workspace_id")]
        organization_id: Option<String>,
        #[arg(long, requires = "organization_id")]
        workspace_id: Option<String>,
    },
    Status {
        #[arg(long,value_parser=profile_id)]
        profile: Option<AccountProfileId>,
    },
    Login {
        #[arg(long,value_parser=profile_id)]
        profile: AccountProfileId,
        #[arg(long)]
        confirm_default_home: bool,
        #[arg(long)]
        codex_executable: Option<PathBuf>,
    },
    Disable {
        #[arg(long,value_parser=profile_id)]
        profile: AccountProfileId,
    },
    Enable {
        #[arg(long,value_parser=profile_id)]
        profile: AccountProfileId,
    },
    Drain {
        #[arg(long,value_parser=profile_id)]
        profile: AccountProfileId,
    },
    Retire {
        #[arg(long,value_parser=profile_id)]
        profile: AccountProfileId,
    },
}
fn credit_policy(raw: &str) -> Result<CreditUsagePolicy, String> {
    match raw {
        "allow" => Ok(CreditUsagePolicy::Allow),
        "disallow" => Ok(CreditUsagePolicy::Disallow),
        _ => Err("Switchboard credit policy must be allow or disallow".into()),
    }
}
fn profile_id(raw: &str) -> Result<AccountProfileId, String> {
    AccountProfileId::try_from(raw.to_owned()).map_err(|e| e.to_string())
}
pub(crate) fn parse(
    args: Vec<OsString>,
) -> Result<HarnessAccountCommand, super::HarnessAccountCommandError> {
    match Arguments::try_parse_from(std::iter::once(OsString::from("harness-account")).chain(args))
    {
        Ok(args) => Ok(HarnessAccountCommand::Run(args)),
        Err(err) if err.kind() == clap::error::ErrorKind::DisplayHelp => {
            Ok(HarnessAccountCommand::Help(err.to_string()))
        }
        Err(err) => Err(super::HarnessAccountCommandError::Arguments(
            err.to_string(),
        )),
    }
}
