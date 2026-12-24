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

mod login;
#[derive(Debug, thiserror::Error)]
pub enum HarnessAccountCommandError {
    #[error("{0}")]
    Arguments(String),
    #[error("harness-account requires asynchronous dispatch")]
    AsyncDispatchRequired,
    #[error("HOME is not set")]
    HomeUnavailable,
    #[error("unknown Switchboard harness profile")]
    UnknownProfile,
    #[error("profile sync for Cursor and Grok Build is deferred to Phase 2")]
    Phase2HarnessDeferred,
    #[error("profile preparation was interrupted")]
    PreparationInterrupted,
    #[error(transparent)]
    ProfileCompiler(#[from] codex_router_host::HarnessAccountsError),
    #[error("weekly floor readback mismatch")]
    FloorMismatch,
    #[error("Switchboard credit policy readback mismatch")]
    CreditPolicyMismatch,
    #[error(
        "Switchboard cannot enforce a positive floor because Cursor reports no weekly quota windows"
    )]
    CursorFloorUnsupported,
    #[error("randomness unavailable")]
    Entropy,
    #[error("Codex device login requires an OAuth profile")]
    OAuthRequired,
    #[error("Codex device login failed")]
    LoginFailed,
    #[error("Codex login timed out")]
    Timeout,
    #[error("Codex login server exited before completion")]
    ChildExited,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Adapter(#[from] codex_account_adapter::CodexAdapterError),
    #[error(transparent)]
    Port(#[from] switchboard_account_contracts::AdapterPortError),
    #[error(transparent)]
    Store(#[from] switchboard_account_store::AccountStoreError),
    #[error(transparent)]
    Label(#[from] switchboard_account_contracts::InvalidProfileLabel),
}
use HarnessAccountCommandError as Error;

struct Accounts {
    root: PathBuf,
    default_home: PathBuf,
    clock: Arc<dyn RuntimeClock>,
    store: AccountStore,
}

impl Accounts {
    async fn load_profile(&self, id: AccountProfileId) -> Result<AccountProfile, Error> {
        self.store
            .load_profile(id)
            .await?
            .ok_or(Error::UnknownProfile)
    }
    async fn profile(&self, id: AccountProfileId) -> Result<AccountProfile, Error> {
        self.store
            .load_profile(id)
            .await?
            .filter(|p| p.harness == AccountHarnessKind::Codex)
            .ok_or(Error::UnknownProfile)
    }
    async fn sync_profile(&self, profile: &AccountProfile) -> Result<(), Error> {
        if matches!(
            profile.harness,
            AccountHarnessKind::Cursor | AccountHarnessKind::GrokBuild
        ) {
            return Err(Error::Phase2HarnessDeferred);
        }
        codex_router_host::HarnessDefaultHomes::beside_codex_home(&self.default_home)?
            .prepare_profile_home(
                std::path::absolute(&self.root)?,
                profile,
                self.clock.clone(),
            )
            .await?;
        Ok(())
    }

    async fn execute(&self, action: Action) -> Result<Vec<AccountProfile>, Error> {
        let now = self.clock.utc_now().timestamp_millis();
        let (id, status) = match action {
            Action::SyncProfile { profile } => {
                let row = self.load_profile(profile).await?;
                self.sync_profile(&row).await?;
                return Ok(vec![row]);
            }
            Action::Floor { profile, value } => {
                let row = self.load_profile(profile).await?;
                if row.harness == AccountHarnessKind::Cursor
                    && value.0.is_some_and(|f| f.as_bps() > 0)
                {
                    return Err(Error::CursorFloorUnsupported);
                }
                self.store.set_weekly_floor(profile, value.0, now).await?;
                let row = self.load_profile(profile).await?;
                if row.weekly_quota_floor_bps != value.0 {
                    return Err(Error::FloorMismatch);
                }
                return Ok(vec![row]);
            }
            Action::CreditPolicy { profile, value } => {
                self.load_profile(profile).await?;
                self.store
                    .set_credit_usage_policy(profile, value, now)
                    .await?;
                let row = self.load_profile(profile).await?;
                if row.credit_usage_policy != value {
                    return Err(Error::CreditPolicyMismatch);
                }
                return Ok(vec![row]);
            }
            Action::Codex(command) => match command {
                Codex::List | Codex::Status { profile: None } => {
                    return self
                        .store
                        .list_profiles(AccountHarnessKind::Codex)
                        .await
                        .map_err(Error::from);
                }
                Codex::Status { profile: Some(id) } => return Ok(vec![self.profile(id).await?]),
                Codex::Add {
                    label,
                    owner_person_id,
                    auth_method,
                } => {
                    return self
                        .add(label, owner_person_id, auth_method)
                        .await
                        .map(|p| vec![p]);
                }
                Codex::Disable { profile } => (profile, ProfileAdminStatus::Disabled),
                Codex::Enable { profile } => (profile, ProfileAdminStatus::Enabled),
                Codex::Drain { profile } => (profile, ProfileAdminStatus::Draining),
                Codex::Retire { profile } => (profile, ProfileAdminStatus::Retired),
                Codex::Login { .. } => return Err(Error::LoginFailed),
            },
        };
        self.profile(id).await?;
        self.store.set_admin_status(id, status, now).await?;
        Ok(vec![self.profile(id).await?])
    }
}

pub(crate) async fn run_harness_account_command(
    command: HarnessAccountCommand,
    context: &CliContext,
    stdout: &mut (impl Write + Send),
    clock: Arc<dyn RuntimeClock>,
) -> Result<(), Error> {
    let args = match command {
        HarnessAccountCommand::Help(text) => {
            return write!(stdout, "{text}").map_err(Error::from);
        }
        HarnessAccountCommand::Run(args) => args,
    };
    let root = args
        .router_root
        .or_else(crate::cli_context::default_router_root_option)
        .ok_or(Error::HomeUnavailable)?;
    let default_home = context
        .env_var("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .ok_or(Error::HomeUnavailable)?
        .join(".codex");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)?;
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE)).await?;
    let accounts = Accounts {
        root,
        default_home,
        clock,
        store,
    };
    if let Action::Codex(Codex::Login {
        profile,
        codex_executable,
    }) = args.action
    {
        return accounts
            .login(profile, codex_executable, stdout, args.json)
            .await;
    }
    let list = matches!(
        args.action,
        Action::Codex(Codex::List | Codex::Status { profile: None })
    );
    let sync = matches!(args.action, Action::SyncProfile { .. });
    let profiles = accounts.execute(args.action).await?;
    if args.json {
        let mut rows = profiles
            .iter()
            .map(|profile| {
                let mut row = json!({
                    "profile_id": profile.profile_id,
                    "label": profile.label,
                    "harness": profile.harness,
                    "credit_usage_policy": profile.credit_usage_policy,
                    "owner_person_id": profile.owner_person_id,
                    "auth_method": profile.auth_method,
                    "admin_status": profile.admin_status,
                    "weekly_quota_floor_bps": profile.weekly_quota_floor_bps
                });
                if sync && let Some(object) = row.as_object_mut() {
                    object.insert("synced".into(), json!(true));
                    object.insert("discovery_status".into(), json!("unchecked"));
                }
                row
            })
            .collect::<Vec<_>>();
        let response = if profiles.len() == 1 && !list {
            rows.pop().ok_or(Error::UnknownProfile)?
        } else {
            json!(rows)
        };
        writeln!(stdout, "{response}")?;
    } else {
        for p in profiles {
            if sync {
                writeln!(
                    stdout,
                    "Synced {:?} profile {} from local files (discovery unchecked)",
                    p.harness,
                    String::from(p.profile_id)
                )?;
                continue;
            }
            writeln!(
                stdout,
                "Switchboard {}  {}  {:?}  harness={:?}  credit_usage_policy={}  weekly floor {}",
                String::from(p.profile_id),
                p.label.as_str(),
                p.admin_status,
                p.harness,
                match p.credit_usage_policy {
                    switchboard_account_contracts::CreditUsagePolicy::Allow => "allow",
                    switchboard_account_contracts::CreditUsagePolicy::Disallow => "disallow",
                },
                p.weekly_quota_floor_bps
                    .map_or_else(|| "clear".into(), |v| format!("{} bps", v.as_bps()))
            )?;
        }
    }
    Ok(())
}
