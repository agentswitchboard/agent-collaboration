use std::{path::Path, sync::Arc, time::Duration};

use central_person_link_client::PersonLinkClient;
use router_clock::RuntimeClock;

use super::CentralCommandError;

/// How long a finished command may wait for its login refresh to save what Sign-in issued.
pub(super) const CLI_REFRESH_DRAIN_BUDGET: Duration = Duration::from_secs(30);

/// Runs one command on a new person client and ends its login refresh before returning.
pub(super) async fn with_person_client<T>(
    target: &Path,
    clock: Arc<dyn RuntimeClock>,
    run: impl AsyncFnOnce(&mut PersonLinkClient) -> Result<T, CentralCommandError>,
) -> Result<T, CentralCommandError> {
    let client = build_person_client(target, clock.clone()).await?;
    with_drained_person_client(client, clock.as_ref(), run).await
}

/// The process exits when its command returns, which would kill a refresh that outlived the
/// command and lose the login. So this waits for the refresh first, whatever the command's
/// result, and returns that result unchanged.
pub(super) async fn with_drained_person_client<T>(
    mut client: PersonLinkClient,
    clock: &dyn RuntimeClock,
    run: impl AsyncFnOnce(&mut PersonLinkClient) -> Result<T, CentralCommandError>,
) -> Result<T, CentralCommandError> {
    let result = run(&mut client).await;
    let deadline = clock.monotonic_now().after(CLI_REFRESH_DRAIN_BUDGET);
    let _ = client.drain_refreshes(deadline).await;
    result
}

/// The caller must pass the client to [`with_drained_person_client`]. Use
/// [`with_person_client`] unless a failure to build needs its own error.
pub(super) async fn build_person_client(
    target: &Path,
    clock: Arc<dyn RuntimeClock>,
) -> Result<PersonLinkClient, CentralCommandError> {
    #[cfg(target_os = "macos")]
    {
        use central_person_link_client::{FleetTarget, LoginKeychainCredential};

        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(std::path::PathBuf::from)
            .ok_or(CentralCommandError::MissingHome)?;
        let path = target.to_owned();
        let target = tokio::task::spawn_blocking(move || FleetTarget::read(&path))
            .await
            .map_err(|_| CentralCommandError::LocalTask)??;
        let store = Arc::new(LoginKeychainCredential::for_target(&target, &home));
        Ok(PersonLinkClient::new(target, store, clock)?)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (target, clock);
        std::future::ready(Err(central_person_link_client::PersonLinkError::from(
            central_person_link_client::FleetCredentialError::UnsupportedPlatform,
        )
        .into()))
        .await
    }
}
