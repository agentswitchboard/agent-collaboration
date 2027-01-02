use super::{
    AccountCommand, AccountCommandError as Error, ArgumentParser, CliError,
    account_command_runtime, router_root_or_default,
};
use codex_router_antigravity_pool::antigravity_topology_a::{
    self as topology, MergeMode, TopologyAError,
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
pub enum ProfileSelector {
    Label(String),
    Home(PathBuf),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AntigravityCommand {
    MergeShared {
        root: PathBuf,
        selector: ProfileSelector,
        shared: Option<PathBuf>,
        backup: Option<PathBuf>,
        mode: MergeMode,
        json: bool,
    },
    Add {
        root: PathBuf,
        label: String,
        profile: Option<PathBuf>,
    },
    Login {
        root: PathBuf,
        label: String,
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
    let merge = verb == "merge-shared";
    let (mut shared, mut backup, mut mode) = (None, None, None);
    while let Some(option) = parser.next_string()? {
        match option.as_str() {
            "--router-root" if root.is_none() => {
                root = Some(PathBuf::from(parser.next_required_value("--router-root")?))
            }
            "--label" if label.is_none() && verb != "list" => {
                label = Some(parser.next_required_value("--label")?)
            }
            "--profile-home" if profile.is_none() && (verb == "add" || merge) => {
                profile = Some(PathBuf::from(parser.next_required_value("--profile-home")?))
            }
            "--json" if !json && (verb == "list" || merge) => json = true,
            "--shared-dir" if merge && shared.is_none() => {
                shared = Some(PathBuf::from(parser.next_required_value("--shared-dir")?))
            }
            "--backup-dir" if merge && backup.is_none() => {
                backup = Some(PathBuf::from(parser.next_required_value("--backup-dir")?))
            }
            "--apply" if merge && mode.is_none() => mode = Some(MergeMode::Apply),
            "--dry-run" if merge && mode.is_none() => mode = Some(MergeMode::DryRun),
            _ => return Err(CliError::UnknownOption { option }),
        }
    }
    let root = router_root_or_default(root)?;
    if merge {
        let selector = match (label, profile) {
            (Some(name), None) => ProfileSelector::Label(name),
            (None, Some(path)) => ProfileSelector::Home(path),
            _ => {
                return Err(CliError::MissingOption {
                    option: "exactly one of --label or --profile-home",
                });
            }
        };
        return Ok(AccountCommand::Antigravity(
            AntigravityCommand::MergeShared {
                root,
                selector,
                shared,
                backup,
                mode: mode.unwrap_or(MergeMode::DryRun),
                json,
            },
        ));
    }
    let label = || label.ok_or(CliError::MissingOption { option: "--label" });
    Ok(AccountCommand::Antigravity(match verb.as_str() {
        "add" => AntigravityCommand::Add {
            root,
            label: label()?,
            profile,
        },
        "login" => AntigravityCommand::Login {
            root,
            label: label()?,
        },
        "list" => AntigravityCommand::List { root, json },
        _ => return Err(CliError::UnknownOption { option: verb }),
    }))
}
pub(super) fn run(out: &mut impl Write, action: AntigravityCommand) -> Result<(), Error> {
    let clock = router_clock::SystemRuntimeClock::new();
    let cli = NativeSignIn::new(&clock);
    account_command_runtime()?.block_on(execute(out, action, &cli, &clock))
}

fn host_shared() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(".gemini/antigravity-cli"))
}
async fn merge_shared(
    root: PathBuf,
    selector: ProfileSelector,
    shared: Option<PathBuf>,
    backup: Option<PathBuf>,
    mode: MergeMode,
    clock: &dyn RuntimeClock,
) -> Result<topology::MergeReport, Error> {
    let database = provider_proxy_database_path(&root);
    let accounts = if database.try_exists()? {
        let store = AsyncSqliteStateStore::open_read_only(&database).await?;
        let rows = store.antigravity_accounts().await?;
        store.close().await?;
        rows
    } else {
        vec![]
    };
    let home = match selector {
        ProfileSelector::Label(name) => accounts
            .iter()
            .find(|a| a.label.as_str() == name)
            .ok_or_else(|| Error::Antigravity("Antigravity account not found".into()))?
            .profile_home
            .path()
            .to_owned(),
        ProfileSelector::Home(path) => path,
    };
    let canonical = home.canonicalize()?;
    let default = host_shared();
    let missing = || Error::Antigravity("An absolute HOME is required".into());
    let target = shared.or_else(|| default.clone()).ok_or_else(missing)?;
    let resolve = |p: &Path| {
        topology::canonical_destination(p).map_err(|e| Error::Antigravity(e.to_string()))
    };
    let mut locks = Vec::new();
    for account in accounts {
        let registered = account.profile_home.path();
        if registered == canonical
            || registered == home
            || registered.canonicalize().is_ok_and(|p| p == canonical)
        {
            if resolve(&target)? != resolve(&default.clone().ok_or_else(missing)?)? {
                return Err(Error::Antigravity(
                    "Registered profile requires the Host shared directory".into(),
                ));
            }
            let lock = lock_file(&root, account.account_id.uuid())?;
            lock.try_lock_exclusive()?;
            locks.push(lock);
        }
    }
    let operation_id = new_identity(clock.utc_now())?;
    let backup_dir = backup.unwrap_or_else(|| {
        root.join("backups/antigravity-topology-a-merge")
            .join(operation_id.to_string())
    });
    topology::merge_profile_to_shared(topology::MergeRequest {
        router_root: root,
        profile_home: home,
        shared_app_data_dir: target,
        backup_dir,
        operation_id,
        mode,
    })
    .await
    .map_err(|e| Error::Antigravity(e.to_string()))
}
async fn status(cli: &NativeSignIn<'_>, home: &Path) -> Result<Option<EnrolledPrincipal>, Error> {
    cli.status(home)
        .await
        .map_err(|_| Error::Antigravity("Could not verify native Antigravity sign-in".into()))
}

async fn native_login(cli: &NativeSignIn<'_>, home: &Path, file: &File) -> Result<(), Error> {
    use rustix::io::{FdFlags, fcntl_setfd};
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let command = cli
        .login(home)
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
        AntigravityCommand::MergeShared { root, .. }
        | AntigravityCommand::Add { root, .. }
        | AntigravityCommand::Login { root, .. }
        | AntigravityCommand::List { root, .. } => root.clone(),
    };
    if let AntigravityCommand::MergeShared {
        selector,
        shared,
        backup,
        mode,
        json,
        ..
    } = action
    {
        let report = merge_shared(root, selector, shared, backup, mode, clock).await?;
        let text = if json {
            serde_json::to_string(&report)
        } else {
            serde_json::to_string_pretty(&report)
        }
        .map_err(|e| Error::Antigravity(e.to_string()))?;
        return writeln!(out, "{text}").map_err(Error::Stdout);
    }
    super::create_router_root(&root)?;
    let root = root.canonicalize()?;
    let store = AsyncSqliteStateStore::open(&provider_proxy_database_path(&root)).await?;
    let accounts = store.antigravity_accounts().await?;
    match action {
        AntigravityCommand::MergeShared { .. } => {
            return Err(Error::Antigravity(
                "Merge requires offline inspection".into(),
            ));
        }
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
        AntigravityCommand::Add { label, profile, .. } => {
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
            let enrollment = lock_file(&root, id.uuid())?;
            enrollment.try_lock_exclusive()?;
            private_directory(&home)?;
            let home = home.canonicalize()?;
            let profile = AntigravityProfileHome::parse(&home)?;
            let directory = File::open(&home)?;
            directory.try_lock_exclusive()?;
            let registered = store.antigravity_accounts().await?;
            if registered
                .iter()
                .any(|a| a.label == name || a.profile_home == profile)
            {
                return Err(Error::Antigravity(
                    "Antigravity label or profile already registered".into(),
                ));
            }
            if let Some(shared) = host_shared() {
                let homes = registered.iter().map(|account| account.profile_home.path());
                let result = if topology::any_profile_has_unmigrated_data(homes, &shared) {
                    topology::verify_profile_topology_a_safety(&home, &shared)
                } else {
                    topology::ensure_profile_topology_a_symlinks(&home, &shared).map(drop)
                };
                match result {
                    Ok(_)
                    | Err(
                        TopologyAError::UnmigratedExistingData { .. }
                        | TopologyAError::SameAsSharedTarget,
                    ) => (),
                    Err(e) => return Err(Error::Antigravity(e.to_string())),
                }
            }
            let principal = match status(cli, &home).await? {
                Some(principal) => principal,
                None => {
                    native_login(cli, &home, &directory).await?;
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
        AntigravityCommand::Login { label, .. } => {
            let account = accounts
                .into_iter()
                .find(|a| a.label.as_str() == label)
                .ok_or_else(|| Error::Antigravity("Antigravity account not found".into()))?;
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
            let outcome = match native_login(cli, home, &file).await {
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
