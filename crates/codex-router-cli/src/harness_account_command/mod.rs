#![deny(clippy::wildcard_enum_match_arm)]
mod credential;
mod output;
mod profiles;
use output::Output;
mod floor;
#[cfg(test)]
mod harness_account_command_test;
mod parse;
use crate::CliContext;
use parse::{Action, Antigravity, Claude, Codex};
pub(crate) use parse::{HarnessAccountCommand, parse};
use router_clock::RuntimeClock;
use std::{io::Write, os::unix::fs::DirBuilderExt, path::PathBuf, sync::Arc};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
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
    #[error("{0}")]
    StatusUnavailable(&'static str),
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
    #[error("Codex login --with-api-key requires an API-key profile")]
    ApiKeyRequired,
    #[error("OAuth profiles cannot accept a sealed credential")]
    OAuthCannotSeal,
    #[error("expected one nonempty credential on stdin")]
    InvalidCredential,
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
    store: tokio::sync::OnceCell<AccountStore>,
}

impl Accounts {
    // A successful live status request must not create, migrate or lock SQLite.
    async fn store(&self) -> Result<&AccountStore, Error> {
        self.store
            .get_or_try_init(|| async {
                AccountStore::open(&self.root.join(HARNESS_ACCOUNTS_DATABASE)).await
            })
            .await
            .map_err(Error::from)
    }
    async fn load_profile(&self, id: AccountProfileId) -> Result<AccountProfile, Error> {
        self.store()
            .await?
            .load_profile(id)
            .await?
            .ok_or(Error::UnknownProfile)
    }
    async fn profile(&self, id: AccountProfileId) -> Result<AccountProfile, Error> {
        self.harness_profile(AccountHarnessKind::Codex, id).await
    }
    async fn sync_profile(&self, profile: &AccountProfile) -> Result<(), Error> {
        if matches!(
            profile.harness,
            AccountHarnessKind::Cursor | AccountHarnessKind::GrokBuild
        ) {
            return Err(Error::Phase2HarnessDeferred);
        }
        let results = self
            .default_homes()
            .await?
            .sync_profile(
                std::path::absolute(&self.root)?,
                profile,
                self.clock.clone(),
            )
            .await?;
        for (id, result) in results {
            result.map_err(|_| {
                std::io::Error::other(format!("Could not sync workspace {}", id.as_str()))
            })?;
        }
        Ok(())
    }

    /// The person's homes, with the address of the Router when it runs.
    async fn default_homes(&self) -> Result<codex_router_host::HarnessDefaultHomes, Error> {
        let homes = codex_router_host::HarnessDefaultHomes::beside_codex_home(&self.default_home)?;
        let router = crate::doctor_command::running_router_endpoints(&self.root).await;
        Ok(match router {
            Some(router) => homes.with_router(router),
            None => homes,
        })
    }

    async fn execute(
        &self,
        action: Action,
        stdout: &mut (impl Write + Send),
        json: bool,
    ) -> Result<Output, Error> {
        let now = self.clock.utc_now().timestamp_millis();
        match action {
            Action::SyncProfile { profile } => {
                let row = self.load_profile(profile).await?;
                self.sync_profile(&row).await?;
                Ok(Output::Synced(row))
            }
            Action::Floor { profile, value } => {
                let row = self.load_profile(profile).await?;
                if row.harness == AccountHarnessKind::Cursor
                    && value.0.is_some_and(|f| f.as_bps() > 0)
                {
                    return Err(Error::CursorFloorUnsupported);
                }
                self.store()
                    .await?
                    .set_weekly_floor(profile, value.0, now)
                    .await?;
                let row = self.load_profile(profile).await?;
                if row.weekly_quota_floor_bps != value.0 {
                    return Err(Error::FloorMismatch);
                }
                Ok(Output::Profile(row))
            }
            Action::CreditPolicy { profile, value } => {
                self.load_profile(profile).await?;
                self.store()
                    .await?
                    .set_credit_usage_policy(profile, value, now)
                    .await?;
                let row = self.load_profile(profile).await?;
                if row.credit_usage_policy != value {
                    return Err(Error::CreditPolicyMismatch);
                }
                Ok(Output::Profile(row))
            }
            Action::Codex(Codex::Manage(action)) => {
                self.manage(AccountHarnessKind::Codex, action, json).await
            }
            Action::Claude(Claude::Manage(action)) => {
                self.manage(AccountHarnessKind::Claude, action, json).await
            }
            Action::Antigravity(Antigravity::Manage(action)) => {
                self.manage(AccountHarnessKind::Antigravity, action, json)
                    .await
            }
            Action::Codex(Codex::Add(add)) => self
                .add(AccountHarnessKind::Codex, add.identity, add.auth_method)
                .await
                .map(Output::Profile),
            Action::Antigravity(Antigravity::Add(add)) => self
                .add(
                    AccountHarnessKind::Antigravity,
                    add.identity,
                    add.auth_method,
                )
                .await
                .map(Output::Profile),
            Action::Claude(Claude::Add {
                identity,
                auth_method,
            }) => self
                .add(AccountHarnessKind::Claude, identity, auth_method)
                .await
                .map(Output::Profile),
            Action::Claude(Claude::SealCredential { profile }) => {
                self.seal(AccountHarnessKind::Claude, profile).await
            }
            Action::Antigravity(Antigravity::SealApiKey { profile }) => {
                self.seal(AccountHarnessKind::Antigravity, profile).await
            }
            Action::Codex(Codex::Login {
                profile,
                codex_executable,
                with_api_key: false,
            }) => {
                self.login(profile, codex_executable, stdout, json).await?;
                Ok(Output::DeviceLogin)
            }
            Action::Codex(Codex::Login {
                profile,
                codex_executable,
                with_api_key: true,
            }) => self
                .login_with_api_key(profile, codex_executable)
                .await
                .map(Output::LoggedIn),
        }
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
    let accounts = Accounts {
        root,
        default_home,
        clock,
        store: tokio::sync::OnceCell::new(),
    };
    Box::pin(codex_router_host::HarnessDefaultHomes::with_wait_reporter(
        |message| eprintln!("{message}"),
        accounts.execute(args.action, stdout, args.json),
    ))
    .await?
    .write(stdout, args.json)
}
