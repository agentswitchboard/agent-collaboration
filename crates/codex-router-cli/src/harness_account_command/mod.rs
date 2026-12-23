#![deny(clippy::wildcard_enum_match_arm)]
mod codex;
mod floor;
#[cfg(test)]
mod harness_account_command_test;
mod parse;
use crate::CliContext;
use parse::{Action, Codex};
pub(crate) use parse::{HarnessAccountCommand, parse};
use router_clock::RuntimeClock;
use serde_json::json;
use std::{io::Write, os::unix::fs::DirBuilderExt, path::PathBuf, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    ProfileAdminStatus,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};

fn error(e: impl ToString) -> String {
    e.to_string()
}

struct Accounts {
    root: PathBuf,
    default_home: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    store: AccountStore,
}

impl Accounts {
    async fn profile(&self, id: AccountProfileId) -> Result<AccountProfile, String> {
        self.store
            .load_profile(id)
            .await
            .map_err(error)?
            .filter(|p| p.harness == AccountHarnessKind::Codex)
            .ok_or_else(|| error("unknown Codex profile"))
    }
    async fn execute(&self, action: Action) -> Result<Vec<AccountProfile>, String> {
        let now = self.clock.utc_now().timestamp_millis();
        let (id, status) = match action {
            Action::Floor { profile, value } => {
                self.profile(profile).await?;
                self.store
                    .set_weekly_floor(profile, value.0, now)
                    .await
                    .map_err(error)?;
                let row = self.profile(profile).await?;
                if row.weekly_quota_floor_bps != value.0 {
                    return Err(error("weekly floor readback mismatch"));
                }
                return Ok(vec![row]);
            }
            Action::Codex(command) => match command {
                Codex::List | Codex::Status { profile: None } => {
                    return self
                        .store
                        .list_profiles(AccountHarnessKind::Codex)
                        .await
                        .map_err(error);
                }
                Codex::Status { profile: Some(id) } => return Ok(vec![self.profile(id).await?]),
                Codex::Add {
                    label,
                    owner_person_id,
                    organization_id,
                    workspace_id,
                } => {
                    return self
                        .add(label, owner_person_id, organization_id, workspace_id)
                        .await
                        .map(|p| vec![p]);
                }
                Codex::Disable { profile } => (profile, ProfileAdminStatus::Disabled),
                Codex::Enable { profile } => (profile, ProfileAdminStatus::Enabled),
                Codex::Drain { profile } => (profile, ProfileAdminStatus::Draining),
                Codex::Retire { profile } => (profile, ProfileAdminStatus::Retired),
                Codex::Login { .. } => return Err(error("login needs an interactive challenge")),
            },
        };
        self.profile(id).await?;
        self.store
            .set_admin_status(id, status, now)
            .await
            .map_err(error)?;
        Ok(vec![self.profile(id).await?])
    }
}

pub(crate) async fn run_harness_account_command(
    command: HarnessAccountCommand,
    context: &CliContext,
    stdout: &mut (impl Write + Send),
    clock: Arc<dyn RuntimeClock>,
) -> Result<(), String> {
    let args = match command {
        HarnessAccountCommand::Help(text) => {
            return write!(stdout, "{text}").map_err(error);
        }
        HarnessAccountCommand::Run(args) => args,
    };
    let root = args
        .router_root
        .or_else(crate::cli_context::default_router_root_option)
        .ok_or_else(|| error("HOME is not set"))?;
    let default_home = context
        .env_var("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or_else(|| error("HOME is not set"))?
        .join(".codex");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .map_err(error)?;
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .map_err(error)?;
    let accounts = Accounts {
        root,
        default_home,
        clock,
        store,
    };
    if let Action::Codex(Codex::Login {
        profile,
        confirm_default_home,
    }) = args.action
    {
        return accounts
            .login(profile, confirm_default_home, stdout, args.json)
            .await;
    }
    let list = matches!(
        args.action,
        Action::Codex(Codex::List | Codex::Status { profile: None })
    );
    let profiles = accounts.execute(args.action).await?;
    if args.json {
        let mut rows = profiles
            .iter()
            .map(|profile| {
                json!({
                    "profile_id": profile.profile_id,
                    "label": profile.label,
                    "credential": profile.credential,
                    "admin_status": profile.admin_status,
                    "weekly_quota_floor_bps": profile.weekly_quota_floor_bps
                })
            })
            .collect::<Vec<_>>();
        let response = if profiles.len() == 1 && !list {
            rows.pop().ok_or_else(|| error("missing profile"))?
        } else {
            json!(rows)
        };
        writeln!(stdout, "{response}").map_err(error)?;
    } else {
        for p in profiles {
            writeln!(
                stdout,
                "{}  {}  {:?}  weekly floor {}",
                String::from(p.profile_id),
                p.label.as_str(),
                p.admin_status,
                p.weekly_quota_floor_bps
                    .map_or_else(|| "clear".into(), |v| format!("{} bps", v.as_bps()))
            )
            .map_err(error)?;
        }
    }
    Ok(())
}
