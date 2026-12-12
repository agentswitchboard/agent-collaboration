use super::{
    AccountCommandError, AccountStatus, AsyncSqliteStateStore, AsyncWeeklyQuotaFloorMutationStore,
    PathBuf, RuntimeCredentialStoreStatus, StateStoreError, Table, UTF8_FULL,
    WeeklyQuotaFloorBasisPoints, Write, account_command_runtime,
};
pub(super) fn list_accounts(
    stdout: &mut impl Write,
    router_root: PathBuf,
) -> Result<(), AccountCommandError> {
    let runtime = account_command_runtime()?;
    let credential_store = runtime
        .block_on(crate::secret_store_factory::open_cli_secret_store_async(
            router_root.join("secrets"),
        ))
        .map_err(|_| AccountCommandError::CredentialStoreInitialization)?;
    let state = runtime.block_on(AsyncSqliteStateStore::open_read_only(
        &codex_router_state::provider_proxy_database_path(&router_root),
    ))?;
    let accounts = runtime.block_on(state.list_accounts())?;
    let policies = runtime.block_on(state.list_account_routing_policies())?;
    let mut table = Table::new();
    table.load_preset(UTF8_FULL);
    table.set_header(["provider", "account", "status", "weekly floor", "OAuth"]);
    for account in accounts {
        let weekly_floor = policies
            .iter()
            .find(|policy| policy.account_id() == account.account_id())
            .map_or_else(
                || "disabled".to_owned(),
                |policy| format!("{}%", policy.weekly_quota_floor_basis_points().percent()),
            );
        let maintenance =
            runtime.block_on(state.load_credential_maintenance(account.account_id()))?;
        let oauth_status = match credential_store.status() {
            RuntimeCredentialStoreStatus::KeyUnavailable => "keychain_locked".to_owned(),
            RuntimeCredentialStoreStatus::MigrationIncomplete { accounts, failure } => {
                if accounts.is_empty() {
                    format!("migration incomplete ({failure})")
                } else {
                    format!("migration incomplete ({failure}): {}", accounts.join(", "))
                }
            }
            RuntimeCredentialStoreStatus::Ready => match maintenance
                .as_ref()
                .filter(|record| {
                    Some(record.credential_generation) == account.active_credential_generation()
                })
                .map(|record| record.state.as_str())
            {
                Some("healthy") => "healthy".to_owned(),
                Some("retrying") => "retrying".to_owned(),
                Some("reauth_required" | "unrefreshable") => "re-login required".to_owned(),
                _ => "unknown".to_owned(),
            },
        };
        table.add_row([
            account.provider().as_str(),
            account.label(),
            account.status().as_str(),
            &weekly_floor,
            &oauth_status,
        ]);
    }
    writeln!(stdout, "{table}").map_err(AccountCommandError::Stdout)?;

    Ok(())
}

pub(super) fn set_weekly_floor(
    stdout: &mut impl Write,
    router_root: PathBuf,
    account_label: String,
    percent: u16,
) -> Result<(), AccountCommandError> {
    let runtime = account_command_runtime()?;
    let database_path = codex_router_state::provider_proxy_database_path(&router_root);
    let floor = if percent == 0 {
        None
    } else {
        let basis_points = percent
            .checked_mul(100)
            .ok_or(AccountCommandError::InvalidWeeklyFloorPercent)?;
        Some(
            WeeklyQuotaFloorBasisPoints::new(basis_points)
                .map_err(|_| AccountCommandError::InvalidWeeklyFloorPercent)?,
        )
    };
    let mutation = runtime
        .block_on(AsyncWeeklyQuotaFloorMutationStore::open(&database_path))
        .map_err(redacted_weekly_floor_state_error)?;
    let mutation_result =
        runtime.block_on(mutation.set_weekly_quota_floor_by_label(&account_label, floor));
    runtime.block_on(mutation.close());
    mutation_result.map_err(redacted_weekly_floor_state_error)?;

    if percent == 0 {
        writeln!(
            stdout,
            "updated weekly floor: {account_label} = disabled (0%)"
        )
        .map_err(AccountCommandError::Stdout)
    } else {
        writeln!(stdout, "updated weekly floor: {account_label} = {percent}%")
            .map_err(AccountCommandError::Stdout)
    }
}

pub(super) fn set_account_status(
    stdout: &mut impl Write,
    router_root: PathBuf,
    account_label: String,
    status: AccountStatus,
) -> Result<(), AccountCommandError> {
    let runtime = account_command_runtime()?;
    let mutation = runtime
        .block_on(AsyncWeeklyQuotaFloorMutationStore::open(
            &codex_router_state::provider_proxy_database_path(&router_root),
        ))
        .map_err(redacted_account_status_state_error)?;
    let mutation_result =
        runtime.block_on(mutation.set_account_status_by_label(&account_label, status));
    runtime.block_on(mutation.close());
    mutation_result.map_err(redacted_account_status_state_error)?;
    writeln!(
        stdout,
        "updated account status: {account_label} = {}",
        status.as_str()
    )
    .map_err(AccountCommandError::Stdout)
}

pub(super) fn redacted_weekly_floor_state_error(error: StateStoreError) -> AccountCommandError {
    match error {
        StateStoreError::WeeklyQuotaFloorDatabaseBusy => {
            AccountCommandError::WeeklyFloorDatabaseBusy
        }
        StateStoreError::WeeklyQuotaFloorSchemaUpgradeRequired => {
            AccountCommandError::WeeklyFloorSchemaUpgradeRequired
        }
        StateStoreError::WeeklyQuotaFloorAccountNotFound => {
            AccountCommandError::WeeklyFloorAccountNotFound
        }
        StateStoreError::WeeklyQuotaFloorAccountLabelAmbiguous => {
            AccountCommandError::WeeklyFloorAccountAmbiguous
        }
        _ => AccountCommandError::WeeklyFloorStateOperationFailed,
    }
}

pub(super) fn redacted_account_status_state_error(error: StateStoreError) -> AccountCommandError {
    match error {
        StateStoreError::AccountStatusDatabaseBusy => {
            AccountCommandError::AccountStatusDatabaseBusy
        }
        StateStoreError::AccountStatusSchemaUpgradeRequired
        | StateStoreError::WeeklyQuotaFloorSchemaUpgradeRequired => {
            AccountCommandError::AccountStatusSchemaUpgradeRequired
        }
        StateStoreError::AccountStatusAccountNotFound => {
            AccountCommandError::AccountStatusAccountNotFound
        }
        StateStoreError::AccountStatusAccountLabelAmbiguous => {
            AccountCommandError::AccountStatusAccountAmbiguous
        }
        _ => AccountCommandError::AccountStatusStateOperationFailed,
    }
}
