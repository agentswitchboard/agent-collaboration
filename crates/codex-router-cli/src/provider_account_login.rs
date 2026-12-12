use super::{
    AccountCommandError, AccountCredentialBundle, AccountLoginFlow, AsyncSqliteStateStore, BufRead,
    CancellationToken, CredentialActivation, CredentialActivationError,
    CredentialActivationRequest, OpenAiOAuthDeviceLoginClient, OpenAiOAuthLoginTokens, PathBuf,
    PendingClaudeOAuthLogin, Provider, RuntimeCredentialStore, Write, account_command_runtime,
    create_router_root, normalize_label, resolve_login_account_id,
    resolve_login_account_id_at_router_root,
};
pub(super) fn login_with_openai_device_auth(
    stdout: &mut impl Write,
    router_root: PathBuf,
    label: String,
    client: &OpenAiOAuthDeviceLoginClient,
    secret_store_override: Option<RuntimeCredentialStore>,
) -> Result<(), AccountCommandError> {
    let label = normalize_label(&label)?;
    let account_id =
        resolve_login_account_id_at_router_root(&router_root, &label, Provider::Openai)?;
    let runtime = account_command_runtime()?;
    let tokens = collect_openai_oauth_tokens(stdout, client, &runtime)?;

    create_router_root(&router_root)?;
    let state = runtime.block_on(AsyncSqliteStateStore::open(
        &codex_router_state::provider_proxy_database_path(&router_root),
    ))?;
    if resolve_login_account_id(&state, &label, Provider::Openai, &runtime)? != account_id {
        return Err(AccountCommandError::DuplicateAccountLabel { label });
    }
    let secret_store = match secret_store_override {
        Some(secret_store) => secret_store,
        None => runtime
            .block_on(crate::secret_store_factory::open_cli_secret_store_async(
                router_root.join("secrets"),
            ))
            .map_err(|_| AccountCommandError::CredentialStoreInitialization)?,
    };

    let mut bundle = AccountCredentialBundle::imported_codex_auth(
        tokens.access_token().expose_secret().to_owned(),
        Some(tokens.refresh_token().expose_secret().to_owned()),
    );
    if let Some(chatgpt_account_id) = tokens.chatgpt_account_id() {
        bundle = bundle.with_chatgpt_account_id(chatgpt_account_id.as_str());
    }
    let activation_request = CredentialActivationRequest::new(
        Provider::Openai,
        account_id.clone(),
        label.clone(),
        bundle.into(),
    );
    runtime
        .block_on(CredentialActivation::activate_login(
            &state,
            &secret_store,
            activation_request,
        ))
        .map_err(map_credential_activation_error)?;
    runtime.block_on(state.close())?;

    writeln!(stdout, "logged in account: {label}").map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "account_id: {}", account_id.as_str()).map_err(AccountCommandError::Stdout)?;
    writeln!(
        stdout,
        "next: codex-router quota refresh --router-root {}",
        router_root.display()
    )
    .map_err(AccountCommandError::Stdout)?;
    Ok(())
}

pub(super) fn collect_openai_oauth_tokens(
    stdout: &mut impl Write,
    client: &OpenAiOAuthDeviceLoginClient,
    runtime: &tokio::runtime::Runtime,
) -> Result<OpenAiOAuthLoginTokens, AccountCommandError> {
    let cancellation = CancellationToken::new();
    let device_code = runtime.block_on(client.request_user_code(&cancellation))?;
    writeln!(
        stdout,
        "Open this URL and enter the code to sign in to OpenAI:"
    )
    .map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "{}", device_code.verification_url()).map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "Code: {}", device_code.user_code()).map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "Waiting for approval...").map_err(AccountCommandError::Stdout)?;
    stdout.flush().map_err(AccountCommandError::Stdout)?;

    runtime
        .block_on(client.complete_device_code_login(&device_code, &cancellation))
        .map_err(Into::into)
}

pub(super) fn collect_claude_oauth_bundle(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    flow: &(impl AccountLoginFlow<PendingLogin = PendingClaudeOAuthLogin> + ?Sized),
) -> Result<codex_router_secret_store::credential_bundle::CredentialBundle, AccountCommandError> {
    let pending = flow.begin_login()?;
    let authorization_url = flow.authorization_url(&pending)?;
    writeln!(stdout, "Open this URL and finish the Claude authorization:")
        .map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "{authorization_url}").map_err(AccountCommandError::Stdout)?;
    write!(stdout, "Paste the returned code#state: ").map_err(AccountCommandError::Stdout)?;
    stdout.flush().map_err(AccountCommandError::Stdout)?;
    let mut pasted_callback = String::new();
    reader.read_line(&mut pasted_callback)?;
    flow.finish_login(pending, &pasted_callback)
        .map_err(Into::into)
}

pub(super) fn map_credential_activation_error(
    error: CredentialActivationError,
) -> AccountCommandError {
    match error {
        CredentialActivationError::AccountProviderMismatch => {
            AccountCommandError::AccountProviderMismatch
        }
        other => AccountCommandError::CredentialActivation(other),
    }
}

pub(super) fn login_with_claude_oauth(
    stdout: &mut impl Write,
    reader: &mut impl BufRead,
    router_root: PathBuf,
    label: String,
    flow: &(impl AccountLoginFlow<PendingLogin = PendingClaudeOAuthLogin> + ?Sized),
    secret_store_override: Option<RuntimeCredentialStore>,
) -> Result<(), AccountCommandError> {
    let label = normalize_label(&label)?;
    let account_id =
        resolve_login_account_id_at_router_root(&router_root, &label, Provider::Claude)?;
    let bundle = collect_claude_oauth_bundle(stdout, reader, flow)?;

    create_router_root(&router_root)?;
    let runtime = account_command_runtime()?;
    let state = runtime.block_on(AsyncSqliteStateStore::open(
        &codex_router_state::provider_proxy_database_path(&router_root),
    ))?;
    if resolve_login_account_id(&state, &label, Provider::Claude, &runtime)? != account_id {
        return Err(AccountCommandError::DuplicateAccountLabel { label });
    }
    let secret_store = match secret_store_override {
        Some(secret_store) => secret_store,
        None => runtime
            .block_on(crate::secret_store_factory::open_cli_secret_store_async(
                router_root.join("secrets"),
            ))
            .map_err(|_| AccountCommandError::CredentialStoreInitialization)?,
    };
    let activation_request = CredentialActivationRequest::new(
        Provider::Claude,
        account_id.clone(),
        label.clone(),
        bundle,
    );
    runtime
        .block_on(CredentialActivation::activate_login(
            &state,
            &secret_store,
            activation_request,
        ))
        .map_err(map_credential_activation_error)?;
    runtime.block_on(state.close())?;

    writeln!(stdout, "logged in Claude account: {label}").map_err(AccountCommandError::Stdout)?;
    writeln!(stdout, "account_id: {}", account_id.as_str()).map_err(AccountCommandError::Stdout)?;
    writeln!(
        stdout,
        "next: codex-router quota refresh --router-root {}",
        router_root.display()
    )
    .map_err(AccountCommandError::Stdout)?;
    Ok(())
}
