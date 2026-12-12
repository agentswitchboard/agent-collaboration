//! Account command glue for router-owned account state.

use std::io::BufRead;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use codex_router_auth::claude_oauth::AccountLoginFlow;
use codex_router_auth::claude_oauth::ClaudeOAuthLoginFlow;
use codex_router_auth::claude_oauth::LoginFlowError;
use codex_router_auth::claude_oauth::PendingClaudeOAuthLogin;
use codex_router_auth::credential_activation::CredentialActivation;
use codex_router_auth::credential_activation::CredentialActivationError;
use codex_router_auth::credential_activation::CredentialActivationRequest;
use codex_router_auth::openai_oauth::OpenAiOAuthDeviceLoginClient;
use codex_router_auth::openai_oauth::OpenAiOAuthDeviceLoginError;
use codex_router_auth::openai_oauth::OpenAiOAuthLoginTokens;
use codex_router_core::ids::AccountId;
use codex_router_core::provider::Provider;
use codex_router_secret_store::SecretStore;
use codex_router_secret_store::account_tokens::AccountCredentialBundle;
use codex_router_secret_store::model::SecretStoreError;
use codex_router_secret_store::runtime_credential_store::RuntimeCredentialStore;
use codex_router_secret_store::runtime_credential_store::RuntimeCredentialStoreStatus;
#[cfg(test)]
use codex_router_state::account::AccountRecord;
use codex_router_state::account::AccountStatus;
use codex_router_state::account_routing_policy::WeeklyQuotaFloorBasisPoints;
use codex_router_state::sqlite::AsyncSqliteStateStore;
use codex_router_state::sqlite::AsyncWeeklyQuotaFloorMutationStore;
use codex_router_state::sqlite::StateStoreError;
use comfy_table::Table;
use comfy_table::presets::UTF8_FULL;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::ArgumentParser;
use crate::CliError;
use crate::router_root_or_default;

#[path = "antigravity_command.rs"]
mod antigravity_command;
pub use antigravity_command::AntigravityCommand;
#[path = "account_help.rs"]
mod account_help;
#[path = "account_login_identity.rs"]
mod account_login_identity;
#[path = "account_options.rs"]
mod account_options;
#[path = "account_removal.rs"]
pub(crate) mod account_removal;
use account_help::{
    ACCOUNT_DISABLE_HELP_TEXT, ACCOUNT_ENABLE_HELP_TEXT, ACCOUNT_HELP_TEXT, ACCOUNT_LIST_HELP_TEXT,
    ACCOUNT_LOGIN_HELP_TEXT, ACCOUNT_REMOVE_HELP_TEXT, ACCOUNT_SET_WEEKLY_FLOOR_HELP_TEXT,
};
#[cfg(test)]
use account_login_identity::account_id_from_label;
use account_login_identity::{
    normalize_label, resolve_login_account_id, resolve_login_account_id_at_router_root,
};
use account_options::{
    AccountLoginOptions, AccountRootOptions, AccountSetWeeklyFloorOptions, AccountStatusOptions,
};

/// Account CLI command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccountCommand {
    Antigravity(AntigravityCommand),
    /// Permanently removes a disabled account and its credentials.
    Remove {
        /// Router-owned root.
        router_root: PathBuf,
        /// Exact display label.
        account_label: String,
    },
    /// Prints account command help.
    Help(&'static str),
    /// Runs provider OAuth login and activates the resulting credentials.
    Login {
        /// Router-owned root.
        router_root: PathBuf,
        /// Display label.
        label: String,
        /// Typed provider flow selected by the shared login dispatcher.
        provider_login_flow: ProviderLoginFlow,
        /// Explicit isolated-root debug plaintext initialization.
        #[cfg(debug_assertions)]
        allow_plaintext_file_secrets: bool,
    },
    /// Lists router-owned accounts.
    List {
        /// Router-owned root.
        router_root: PathBuf,
    },
    /// Changes one account's lifecycle status while retaining its credentials.
    SetStatus {
        /// Router-owned root.
        router_root: PathBuf,
        /// Exact display label used to resolve one account.
        account_label: String,
        /// Lifecycle status to persist.
        status: AccountStatus,
    },
    /// Sets or disables one account's weekly quota floor.
    SetWeeklyFloor {
        /// Router-owned root.
        router_root: PathBuf,
        /// Exact display label used to resolve one account.
        account_label: String,
        /// Integer percentage from zero through fifteen.
        percent: u16,
    },
}

/// Provider-specific OAuth flow selected by `account login --provider`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderLoginFlow {
    /// Router-native OpenAI OAuth device-code flow.
    OpenAiDevice,
    /// Claude's hosted callback and pasted code#state flow.
    ClaudeOAuth,
}

impl AccountCommand {
    pub(crate) fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let Some(command) = parser.next_string()? else {
            return Err(CliError::MissingCommand {
                command: "account".to_owned(),
            });
        };

        match command.as_str() {
            "antigravity" => antigravity_command::parse(parser),
            "remove" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(ACCOUNT_REMOVE_HELP_TEXT));
                }
                let options = AccountStatusOptions::parse(parser)?;
                Ok(Self::Remove {
                    router_root: options.router_root()?,
                    account_label: options.account_label()?,
                })
            }
            "--help" | "-h" | "help" => {
                parser.reject_remaining()?;
                Ok(Self::Help(ACCOUNT_HELP_TEXT))
            }
            "login" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(ACCOUNT_LOGIN_HELP_TEXT));
                }
                let options = AccountLoginOptions::parse(parser)?;
                let provider = options.provider.unwrap_or(Provider::Openai);
                let provider_login_flow = match provider {
                    Provider::Openai => ProviderLoginFlow::OpenAiDevice,
                    Provider::Claude => ProviderLoginFlow::ClaudeOAuth,
                };
                Ok(Self::Login {
                    router_root: options.router_root()?,
                    label: options.label()?,
                    provider_login_flow,
                    #[cfg(debug_assertions)]
                    allow_plaintext_file_secrets: options.allow_plaintext_file_secrets,
                })
            }
            "list" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(ACCOUNT_LIST_HELP_TEXT));
                }
                let options = AccountRootOptions::parse(parser)?;
                Ok(Self::List {
                    router_root: options.router_root()?,
                })
            }
            "enable" | "disable" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(if command == "enable" {
                        ACCOUNT_ENABLE_HELP_TEXT
                    } else {
                        ACCOUNT_DISABLE_HELP_TEXT
                    }));
                }
                let options = AccountStatusOptions::parse(parser)?;
                Ok(Self::SetStatus {
                    router_root: options.router_root()?,
                    account_label: options.account_label()?,
                    status: if command == "enable" {
                        AccountStatus::Enabled
                    } else {
                        AccountStatus::Disabled
                    },
                })
            }
            "set-weekly-floor" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(ACCOUNT_SET_WEEKLY_FLOOR_HELP_TEXT));
                }
                let options = AccountSetWeeklyFloorOptions::parse(parser)?;
                Ok(Self::SetWeeklyFloor {
                    router_root: options.router_root()?,
                    account_label: options.account_label()?,
                    percent: options.percent()?,
                })
            }
            unknown => Err(CliError::UnknownCommand {
                command: format!("account {unknown}"),
            }),
        }
    }
}

/// Account command failure.
#[derive(Debug, Error)]
pub enum AccountCommandError {
    #[error(transparent)]
    AntigravityRegistry(#[from] codex_router_state::antigravity_accounts::RegistryError),
    #[error("{0}")]
    Antigravity(String),
    /// State-owned account removal was refused or failed.
    #[error(transparent)]
    RemovalState(#[from] codex_router_state::sqlite::AccountRemovalError),
    /// Removal label did not identify one configured account.
    #[error("account '{account_label}' was not found")]
    RemovalAccountNotFound { account_label: String },
    /// Legacy state contains more than one account with the label.
    #[error("account removal label '{account_label}' is ambiguous")]
    RemovalAccountAmbiguous { account_label: String },
    /// Cleanup failed before the relational deletion could commit.
    #[error("account credential cleanup failed; account remains disabled; retry account remove")]
    RemovalCredentialCleanup,
    /// Router root creation failed.
    #[error("failed to create router root {path}: {source}")]
    CreateRouterRoot {
        /// Router root path.
        path: PathBuf,
        /// IO source.
        #[source]
        source: std::io::Error,
    },
    /// An account id already belongs to another provider.
    #[error("account provider does not match OpenAI credential import")]
    AccountProviderMismatch,
    /// Display label was empty.
    #[error("account label must not be empty")]
    EmptyLabel,
    /// Another provider or account already owns this globally unique label.
    #[error("account label already exists: {label}")]
    DuplicateAccountLabel {
        /// Existing display label.
        label: String,
    },
    /// A setter option was supplied more than once.
    #[error("weekly floor option supplied more than once: {option}")]
    DuplicateWeeklyFloorOption {
        /// Duplicated option name.
        option: &'static str,
    },
    /// The configured percentage was not an integer in the supported range.
    #[error("weekly floor percent must be an integer from 0 through 15")]
    InvalidWeeklyFloorPercent,
    /// A lifecycle status option was supplied more than once.
    #[error("account status option supplied more than once: {option}")]
    DuplicateAccountStatusOption {
        /// Duplicated option name.
        option: &'static str,
    },
    /// Provider login option was supplied more than once.
    #[error("account login option supplied more than once: {option}")]
    DuplicateAccountLoginOption {
        /// Duplicated option name.
        option: &'static str,
    },
    /// OpenAI OAuth device-code login failed.
    #[error(transparent)]
    OpenAiOAuth(#[from] OpenAiOAuthDeviceLoginError),
    /// Claude OAuth flow could not safely produce account credentials.
    #[error(transparent)]
    ClaudeOAuth(#[from] LoginFlowError),
    /// No configured account has the supplied exact label.
    #[error("weekly floor account label did not match a configured account")]
    WeeklyFloorAccountNotFound,
    /// More than one configured account has the supplied exact label.
    #[error("weekly floor account label matched more than one configured account")]
    WeeklyFloorAccountAmbiguous,
    /// SQLite writer contention exceeded the state layer's bounded retry window.
    #[error("failed to update weekly floor: database is busy; retry the command")]
    WeeklyFloorDatabaseBusy,
    /// The router must migrate the database before the setter can write policy.
    #[error("weekly quota floor requires a compatible upgraded router database")]
    WeeklyFloorSchemaUpgradeRequired,
    /// A weekly-floor state operation failed without exposing storage details.
    #[error("weekly floor state operation failed")]
    WeeklyFloorStateOperationFailed,
    /// Account status could not acquire the SQLite writer lock in time.
    #[error("failed to update account status: database is busy; retry the command")]
    AccountStatusDatabaseBusy,
    /// The router must migrate the database before the status command can write state.
    #[error("account status requires a compatible upgraded router database")]
    AccountStatusSchemaUpgradeRequired,
    /// No configured account has the supplied exact label.
    #[error("account status target did not match a configured account")]
    AccountStatusAccountNotFound,
    /// More than one configured account has the supplied exact label.
    #[error("account status target label matched more than one configured account")]
    AccountStatusAccountAmbiguous,
    /// An account status operation failed without exposing storage details.
    #[error("account status update failed")]
    AccountStatusStateOperationFailed,
    /// Secret-store operation failed.
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    /// Cross-process credential authority could not be established.
    #[error("account credential lock unavailable")]
    CredentialLockUnavailable,
    /// Process-scoped encrypted credential storage could not be initialized.
    #[error("encrypted credential store could not be initialized")]
    CredentialStoreInitialization,
    /// Auth-owned credential activation failed.
    #[error(transparent)]
    CredentialActivation(CredentialActivationError),
    /// State-store operation failed.
    #[error(transparent)]
    StateStore(#[from] StateStoreError),
    /// Tokio runtime failed to initialize.
    #[error(transparent)]
    Runtime(#[from] std::io::Error),
    /// Stdout write failed.
    #[error("failed to write stdout: {0}")]
    Stdout(std::io::Error),
}

/// Runs an account command.
pub fn run_account_command(
    stdout: &mut impl Write,
    command: AccountCommand,
) -> Result<(), AccountCommandError> {
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    run_account_command_with_input(stdout, &mut reader, command)
}

pub(crate) fn run_account_command_with_input(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    command: AccountCommand,
) -> Result<(), AccountCommandError> {
    let openai_client = OpenAiOAuthDeviceLoginClient::new();
    run_account_command_with_input_and_openai_client(stdout, reader, command, &openai_client)
}

pub(crate) fn run_account_command_with_input_and_openai_client(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    command: AccountCommand,
    openai_client: &OpenAiOAuthDeviceLoginClient,
) -> Result<(), AccountCommandError> {
    run_account_command_with_input_and_provider_flows_and_store_overrides(
        stdout,
        reader,
        command,
        openai_client,
        None,
        None,
        None,
    )
}

#[cfg(test)]
pub(crate) fn run_account_command_with_input_and_openai_client_and_secret_store(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    command: AccountCommand,
    openai_client: &OpenAiOAuthDeviceLoginClient,
    secret_store: RuntimeCredentialStore,
) -> Result<(), AccountCommandError> {
    run_account_command_with_input_and_provider_flows_and_store_overrides(
        stdout,
        reader,
        command,
        openai_client,
        Some(secret_store),
        None,
        None,
    )
}

#[cfg(all(test, target_os = "macos"))]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
pub(crate) fn run_account_command_with_input_and_claude_flow_and_secret_store(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    command: AccountCommand,
    claude_flow: &impl AccountLoginFlow<PendingLogin = PendingClaudeOAuthLogin>,
    secret_store: RuntimeCredentialStore,
) -> Result<(), AccountCommandError> {
    assert!(
        matches!(
            &command,
            AccountCommand::Login {
                provider_login_flow: ProviderLoginFlow::ClaudeOAuth,
                ..
            }
        ),
        "test Claude login runner requires a Claude login command"
    );
    let openai_client = OpenAiOAuthDeviceLoginClient::new();
    let claude_flow_override: &dyn AccountLoginFlow<PendingLogin = PendingClaudeOAuthLogin> =
        claude_flow;
    run_account_command_with_input_and_provider_flows_and_store_overrides(
        stdout,
        reader,
        command,
        &openai_client,
        None,
        Some(claude_flow_override),
        Some(secret_store),
    )
}

fn run_account_command_with_input_and_provider_flows_and_store_overrides(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    command: AccountCommand,
    openai_client: &OpenAiOAuthDeviceLoginClient,
    openai_secret_store_override: Option<RuntimeCredentialStore>,
    claude_flow_override: Option<&dyn AccountLoginFlow<PendingLogin = PendingClaudeOAuthLogin>>,
    claude_secret_store_override: Option<RuntimeCredentialStore>,
) -> Result<(), AccountCommandError> {
    match command {
        AccountCommand::Antigravity(action) => antigravity_command::run(stdout, action),
        AccountCommand::Remove {
            router_root,
            account_label,
        } => account_removal::remove_account(stdout, router_root, account_label),
        AccountCommand::Help(text) => stdout
            .write_all(text.as_bytes())
            .map_err(AccountCommandError::Stdout),
        AccountCommand::Login {
            router_root,
            label,
            provider_login_flow,
            #[cfg(debug_assertions)]
            allow_plaintext_file_secrets,
        } => {
            #[cfg(debug_assertions)]
            if allow_plaintext_file_secrets {
                crate::secret_store_factory::initialize_plaintext_debug_root(
                    &router_root.join("secrets"),
                )
                .map_err(AccountCommandError::SecretStore)?;
            }
            match provider_login_flow {
                ProviderLoginFlow::OpenAiDevice => login_with_openai_device_auth(
                    stdout,
                    router_root,
                    label,
                    openai_client,
                    openai_secret_store_override,
                ),
                ProviderLoginFlow::ClaudeOAuth => match claude_flow_override {
                    Some(claude_flow) => login_with_claude_oauth(
                        stdout,
                        reader,
                        router_root,
                        label,
                        claude_flow,
                        claude_secret_store_override,
                    ),
                    None => login_with_claude_oauth(
                        stdout,
                        reader,
                        router_root,
                        label,
                        &ClaudeOAuthLoginFlow::new(),
                        claude_secret_store_override,
                    ),
                },
            }
        }
        AccountCommand::List { router_root } => list_accounts(stdout, router_root),
        AccountCommand::SetStatus {
            router_root,
            account_label,
            status,
        } => set_account_status(stdout, router_root, account_label, status),
        AccountCommand::SetWeeklyFloor {
            router_root,
            account_label,
            percent,
        } => set_weekly_floor(stdout, router_root, account_label, percent),
    }
}

#[path = "provider_account_login.rs"]
mod provider_account_login;
#[cfg(test)]
use provider_account_login::{collect_claude_oauth_bundle, map_credential_activation_error};
use provider_account_login::{login_with_claude_oauth, login_with_openai_device_auth};
#[path = "account_administration.rs"]
mod account_administration;
#[cfg(test)]
use account_administration::redacted_account_status_state_error;
use account_administration::{list_accounts, set_account_status, set_weekly_floor};
#[path = "account_import.rs"]
mod account_import;
pub use account_import::{AccountImportRequest, import_codex_auth_from_request_async};

#[cfg(test)]
#[path = "account_tests.rs"]
mod account_tests;

fn account_command_runtime() -> Result<tokio::runtime::Runtime, AccountCommandError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(AccountCommandError::Runtime)
}

fn create_router_root(router_root: &Path) -> Result<(), AccountCommandError> {
    std::fs::create_dir_all(router_root).map_err(|source| AccountCommandError::CreateRouterRoot {
        path: router_root.to_path_buf(),
        source,
    })
}
