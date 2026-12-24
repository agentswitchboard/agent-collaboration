//! Bind an already signed-in profile to this isolated run without starting a login.
use super::{HostResult, LaunchMode, LaunchOptions};
use acp_provider_adapters::antigravity_profile_adapter::{
    AntigravityCliPort, NativeAntigravityCli,
};
use codex_router_state::{
    antigravity_accounts::{
        AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome, EnrolledPrincipal,
    },
    provider_proxy_database_path,
    sqlite::AsyncSqliteStateStore,
};
use router_clock::RuntimeClock;

pub(super) async fn prepare_profile(
    options: &LaunchOptions,
    clock: &dyn RuntimeClock,
) -> HostResult<()> {
    let Some(home) = options.antigravity_home() else {
        return Ok(());
    };
    super::host_context::private_directory(home)?;
    let profile = AntigravityProfileHome::parse(home)?;
    let directory = std::fs::File::open(home)?;
    directory.try_lock()?;
    let path = provider_proxy_database_path(&options.router_root());
    if options.mode == LaunchMode::Resume && !path.is_file() {
        return Err("missing Antigravity account store for resume".into());
    }
    let store = AsyncSqliteStateStore::open(&path).await?;
    let result = match options.mode {
        LaunchMode::Fresh => enroll(options, &store, &profile, clock).await,
        LaunchMode::Resume => match store.antigravity_accounts().await?.as_slice() {
            [account] if account.profile_home == profile => Ok(()),
            _ => Err("expected the same single enrolled Antigravity profile for resume".into()),
        },
    };
    store.close().await?;
    result
}

async fn enroll(
    options: &LaunchOptions,
    store: &AsyncSqliteStateStore,
    profile: &AntigravityProfileHome,
    clock: &dyn RuntimeClock,
) -> HostResult<()> {
    let cli = NativeAntigravityCli {
        executable: options.provider.executable.clone(),
    };
    let status = cli
        .status(profile.path())
        .await
        .map_err(|_| "could not read Antigravity login status")?
        .ok_or("Antigravity profile is not signed in")?;
    let principal = EnrolledPrincipal::from_status(&status)?;
    store
        .register_antigravity_account(
            AntigravityAccountId::try_from(uuid::Uuid::now_v7())?,
            &AntigravityAccountLabel::parse("debug")?,
            profile,
            &principal,
            clock.utc_now(),
        )
        .await?;
    Ok(())
}
