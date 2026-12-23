//! The boot Claude worker under a managed account: its launch environment, the
//! door it confirms, the usage reports that feed the account's health, and the
//! retirement that ends that door's epoch.
use crate::HarnessAccountsRuntime;
use claude_account_adapter::ClaudeLaunchSpec;
use std::sync::Arc;
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_session_events::{ProviderSessionEventHub, SessionUsageObserver};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;
use workspace_ids::PersonId;

/// Put the boot Claude launch under one of the owner's managed profiles: the
/// profile's cleared, allowlisted environment replaces the ambient one before the
/// launch is qualified. Its door stays Starting until the worker initializes.
pub(crate) async fn start_claude_under_account(
    accounts: &HarnessAccountsRuntime,
    owner: Option<&PersonId>,
    launch: &mut crate::ExternalProviderLaunch,
) -> Result<ClaudeLaunchSpec, String> {
    let owner = owner.ok_or("this Mac's enrollment names no owner")?;
    let spec = accounts
        .prepare_claude_startup_launch(owner)
        .await
        .map_err(|error| error.to_string())?;
    if let Err(error) = crate::apply_claude_launch_spec(launch, &spec) {
        if let Err(failed) = accounts.fail_claude_door_start(spec.profile_id, spec.epoch) {
            tracing::warn!(%failed, "the Claude account door could not record its failed start");
        }
        return Err(error.to_string());
    }
    Ok(spec)
}

/// The confirmed boot door. When the worker retires (or the Host lets go of it),
/// its epoch ends: the door turns unhealthy with backoff, every session on it must
/// restore onto its pin, and the usage feed stops.
pub(crate) struct RetiringClaudeDoor {
    accounts: Arc<HarnessAccountsRuntime>,
    profile_id: AccountProfileId,
    epoch: DoorEpoch,
    usage_stop: Option<CancellationToken>,
}

impl Drop for RetiringClaudeDoor {
    fn drop(&mut self) {
        if let Some(stop) = &self.usage_stop {
            stop.cancel();
        }
        if let Err(error) = self
            .accounts
            .on_claude_door_crashed(self.profile_id, self.epoch)
        {
            tracing::warn!(%error, "could not retire the Claude worker's account epoch");
        }
    }
}

/// Passes the Claude endpoint's usage reports on without waiting: the hub calls
/// it while a session history is locked.
struct ClaudeUsageForwarder {
    endpoint_id: String,
    reports: UnboundedSender<String>,
}

impl SessionUsageObserver for ClaudeUsageForwarder {
    fn usage_observed(&self, session: &message_board::SessionRef, usage_json: &str) {
        if String::from(session.endpoint.endpoint_id.clone()) == self.endpoint_id {
            let _feed_stopped = self.reports.send(usage_json.to_owned());
        }
    }
}

/// The confirmed boot door, and its usage reports fed into the profile's health
/// until the door retires. No lock is held while the controller observes them.
pub(crate) fn retiring_claude_door(
    accounts: &Arc<HarnessAccountsRuntime>,
    owner: PersonId,
    spec: &ClaudeLaunchSpec,
    hub: Option<&Arc<ProviderSessionEventHub>>,
    endpoint_id: String,
) -> RetiringClaudeDoor {
    let profile_id = spec.profile_id;
    let usage_stop = hub.and_then(|hub| {
        let (reports, mut received) = unbounded_channel::<String>();
        let installed = hub.install_usage_observer(Arc::new(ClaudeUsageForwarder {
            endpoint_id,
            reports,
        }));
        if !installed {
            tracing::warn!("another usage observer is installed; Claude rate limits are not fed");
            return None;
        }
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let accounts = accounts.clone();
        tokio::spawn(async move {
            loop {
                let report = tokio::select! {
                    () = stopped.cancelled() => break,
                    report = received.recv() => report,
                };
                let Some(report) = report else { break };
                if let Err(error) = accounts
                    .observe_claude_usage_update(&owner, profile_id, &report)
                    .await
                {
                    tracing::warn!(%error, "a Claude usage report could not update its account");
                }
            }
        });
        Some(stop)
    });
    RetiringClaudeDoor {
        accounts: accounts.clone(),
        profile_id,
        epoch: spec.epoch,
        usage_stop,
    }
}
