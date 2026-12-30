use super::{
    AccountCommand, AccountCommandError as Error, ArgumentParser, CliError,
    account_command_runtime, router_root_or_default,
};
use codex_router_antigravity_pool::native_sign_in::NativeSignIn;
use codex_router_antigravity_pool::profile_lock::{lock_file, private_directory};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
        ReauthResult, new_identity,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use fs2::FileExt;
use router_clock::RuntimeClock;
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AntigravityCommand {
    Add {
        root: PathBuf,
        label: String,
        no_browser: bool,
        profile: Option<PathBuf>,
    },
    Login {
        root: PathBuf,
        label: String,
        no_browser: bool,
    },
    List {
        root: PathBuf,
        json: bool,
    },
}

pub(super) fn parse(parser: &mut ArgumentParser) -> Result<AccountCommand, CliError> {
    let Some(verb) = parser.next_string()? else {
        return Ok(AccountCommand::Help(super::ACCOUNT_HELP_TEXT));
    };
    if matches!(verb.as_str(), "help" | "-h" | "--help") || parser.next_if_help()? {
        parser.reject_remaining()?;
        return Ok(AccountCommand::Help(super::ACCOUNT_HELP_TEXT));
    }
    let (mut root, mut label, mut profile, mut json) = (None, None, None, false);
    let mut mode = None;
    while let Some(option) = parser.next_string()? {
        match option.as_str() {
            "--router-root" if root.is_none() => {
                root = Some(PathBuf::from(parser.next_required_value("--router-root")?))
            }
            "--label" if label.is_none() && verb != "list" => {
                label = Some(parser.next_required_value("--label")?)
            }
            "--profile-home" if profile.is_none() && verb == "add" => {
                profile = Some(PathBuf::from(parser.next_required_value("--profile-home")?))
            }
            "--browser" | "--no-browser"
                if mode.is_none() && matches!(verb.as_str(), "add" | "login") =>
            {
                mode = Some(option == "--no-browser")
            }
            "--json" if !json && verb == "list" => json = true,
            _ => return Err(CliError::UnknownOption { option }),
        }
    }
    let root = router_root_or_default(root)?;
    let label = || label.ok_or(CliError::MissingOption { option: "--label" });
    Ok(AccountCommand::Antigravity(match verb.as_str() {
        "add" => AntigravityCommand::Add {
            root,
            label: label()?,
            no_browser: no_browser_mode(mode, std::env::vars_os()),
            profile,
        },
        "login" => AntigravityCommand::Login {
            root,
            label: label()?,
            no_browser: no_browser_mode(mode, std::env::vars_os()),
        },
        "list" => AntigravityCommand::List { root, json },
        _ => return Err(CliError::UnknownOption { option: verb }),
    }))
}
fn no_browser_mode(
    explicit: Option<bool>,
    mut env: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> bool {
    explicit.unwrap_or_else(|| {
        env.any(|(key, value)| {
            let name = key.as_encoded_bytes();
            !value.is_empty() && (name.starts_with(b"SSH_") || name.starts_with(b"REX_"))
        })
    })
}

fn check_profile_location(home: &Path) -> Result<(), Error> {
    let reject_temporary = |path: &Path| {
        if path.starts_with("/private/tmp") || path.starts_with("/tmp") {
            return Err(Error::Antigravity(
                "Antigravity profile home cannot be under ephemeral /tmp or /private/tmp".into(),
            ));
        }
        Ok(())
    };
    reject_temporary(home)?;
    AntigravityProfileHome::parse(home)?;
    for ancestor in home.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(_) => return reject_temporary(&ancestor.canonicalize()?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::Antigravity("Cannot resolve profile home".into()))
}

pub(super) fn run(out: &mut impl Write, action: AntigravityCommand) -> Result<(), Error> {
    let clock = router_clock::SystemRuntimeClock::new();
    let cli = NativeSignIn::new(&clock);
    account_command_runtime()?.block_on(execute(out, action, &cli, &clock))
}

async fn status(cli: &NativeSignIn<'_>, home: &Path) -> Result<Option<EnrolledPrincipal>, Error> {
    cli.status(home)
        .await
        .map_err(|_| Error::Antigravity("Could not verify native Antigravity sign-in".into()))
}

async fn native_login(
    cli: &NativeSignIn<'_>,
    home: &Path,
    file: &File,
    no_browser: bool,
) -> Result<(), Error> {
    use rustix::io::{FdFlags, fcntl_setfd};
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let command = cli
        .login_with_mode(home, no_browser)
        .map_err(|_| Error::Antigravity("Invalid native profile".into()))?;
    let mut command = tokio::process::Command::from(command);
    command.kill_on_drop(true);
    fcntl_setfd(file, FdFlags::empty()).map_err(std::io::Error::from)?;
    let spawned = command.spawn();
    fcntl_setfd(file, FdFlags::CLOEXEC).map_err(std::io::Error::from)?;
    let mut child = spawned?;
    let result = tokio::select! {
        status=child.wait()=>Some(status?),
        _=interrupt.recv()=>None,
        _=terminate.recv()=>None,
    };
    if result.is_none() {
        if let Some(group) = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id.cast_signed()))
        {
            let _signal = rustix::process::kill_process_group(group, rustix::process::Signal::TERM);
        }
        child.wait().await?;
    }
    if result.is_some_and(|s| s.success()) {
        Ok(())
    } else {
        Err(Error::Antigravity(
            "Native Antigravity login did not complete".into(),
        ))
    }
}

async fn execute(
    out: &mut impl Write,
    action: AntigravityCommand,
    cli: &NativeSignIn<'_>,
    clock: &dyn RuntimeClock,
) -> Result<(), Error> {
    let root = match &action {
        AntigravityCommand::Add { root, .. }
        | AntigravityCommand::Login { root, .. }
        | AntigravityCommand::List { root, .. } => root.clone(),
    };
    if let AntigravityCommand::Add { profile, .. } = &action {
        check_profile_location(&std::path::absolute(profile.as_ref().unwrap_or(&root))?)?;
    }
    super::create_router_root(&root)?;
    let root = root.canonicalize()?;
    let store = AsyncSqliteStateStore::open(&provider_proxy_database_path(&root)).await?;
    let accounts = store.antigravity_accounts().await?;
    match action {
        AntigravityCommand::List { json, .. } => {
            let mut rows = Vec::new();
            for a in accounts {
                let state=match a.fence.state{
                    codex_router_state::antigravity_accounts::AccountAuthState::Valid=>"valid",
                    codex_router_state::antigravity_accounts::AccountAuthState::NeedsSignIn=>"needs_sign_in",
                    codex_router_state::antigravity_accounts::AccountAuthState::Reauthenticating(_)=>"reauthenticating",
                    codex_router_state::antigravity_accounts::AccountAuthState::PrincipalMismatch=>"principal_mismatch",
                };
                if json {
                    rows.push(serde_json::json!({"account_id":a.account_id.uuid().to_string(),"label":a.label.as_str(),"principal_redacted":a.principal.redacted(),"auth_state":state,"auth_revision":a.fence.revision}));
                } else {
                    writeln!(
                        out,
                        "{}  {}  {state}",
                        a.label.as_str(),
                        a.principal.redacted()
                    )
                    .map_err(Error::Stdout)?;
                }
            }
            if json {
                writeln!(out, "{}", serde_json::Value::Array(rows)).map_err(Error::Stdout)?;
            }
        }
        AntigravityCommand::Add {
            label,
            profile,
            no_browser,
            ..
        } => {
            let name = AntigravityAccountLabel::parse(&label)?;
            let id = AntigravityAccountId::new(clock.utc_now())?;
            let home = profile.unwrap_or_else(|| {
                root.join("antigravity-accounts")
                    .join(id.uuid().to_string())
                    .join("home")
            });
            if !home.is_absolute() {
                return Err(Error::Antigravity("Profile home must be absolute".into()));
            }
            check_profile_location(&home)?;
            let enrollment = lock_file(&root, id.uuid())?;
            enrollment.try_lock_exclusive()?;
            private_directory(&home)?;
            let home = home.canonicalize()?;
            check_profile_location(&home)?;
            let profile = AntigravityProfileHome::parse(&home)?;
            let directory = File::open(&home)?;
            directory.try_lock_exclusive()?;
            if store
                .antigravity_accounts()
                .await?
                .iter()
                .any(|a| a.label == name || a.profile_home == profile)
            {
                return Err(Error::Antigravity(
                    "Antigravity label or profile already registered".into(),
                ));
            }
            let principal = match status(cli, &home).await? {
                Some(principal) => principal,
                None => {
                    native_login(cli, &home, &directory, no_browser).await?;
                    status(cli, &home)
                        .await?
                        .ok_or_else(|| Error::Antigravity("Antigravity requires sign-in".into()))?
                }
            };
            store
                .register_antigravity_account(id, &name, &profile, &principal, clock.utc_now())
                .await?;
            writeln!(out, "Registered Antigravity account '{label}'").map_err(Error::Stdout)?;
        }
        AntigravityCommand::Login {
            label, no_browser, ..
        } => {
            let account = accounts
                .into_iter()
                .find(|a| a.label.as_str() == label)
                .ok_or_else(|| Error::Antigravity("Antigravity account not found".into()))?;
            check_profile_location(account.profile_home.path())?;
            let id = account.account_id;
            let file = lock_file(&root, id.uuid())?;
            if file.try_lock_exclusive().is_err() {
                let message = if FileExt::try_lock_shared(&file).is_ok() {
                    "has active turns in flight. Wait for them to finish before re-authenticating"
                } else {
                    "is already re-authenticating (native login process still active)"
                };
                return Err(Error::Antigravity(format!(
                    "Antigravity account '{label}' {message}"
                )));
            }
            let attempt = new_identity(clock.utc_now())?;
            store
                .begin_reauth(id, attempt, true, clock.utc_now())
                .await?;
            let home = account.profile_home.path();
            let outcome = match native_login(cli, home, &file, no_browser).await {
                Ok(()) => match status(cli, home).await {
                    Ok(Some(current)) if current == account.principal => ReauthResult::Valid,
                    Ok(Some(_)) => ReauthResult::PrincipalMismatch,
                    _ => ReauthResult::NeedsSignIn,
                },
                Err(_) => ReauthResult::NeedsSignIn,
            };
            store
                .finish_reauth(id, attempt, outcome, clock.utc_now())
                .await?;
            if outcome != ReauthResult::Valid {
                return Err(Error::Antigravity(format!(
                    "Antigravity account '{label}' requires sign-in with its original principal ({outcome:?})"
                )));
            }
            writeln!(out, "Signed in to Antigravity account '{label}'").map_err(Error::Stdout)?;
        }
    }
    store.close().await?;
    Ok(())
}

#[cfg(test)]
#[path = "antigravity/antigravity_command_test.rs"]
mod tests;
