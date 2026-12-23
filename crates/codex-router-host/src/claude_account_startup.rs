//! Claude workers under managed accounts: the launch environment of each, the
//! door epoch that ends when a worker retires, and the endpoint's usage feed that
//! carries every session's rate-limit reports to its pinned profile's health.
use crate::HarnessAccountsRuntime;
use claude_account_adapter::ClaudeLaunchSpec;
use std::{future::Future, sync::Arc};
use switchboard_account_contracts::{AccountProfileId, DoorEpoch};
use switchboard_session_events::{ProviderSessionEventHub, SessionUsageObserver};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use workspace_ids::{MachineId, PersonId, SessionRef};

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

/// A confirmed worker door. When the worker retires (or the Host lets go of it),
/// its epoch ends: the door turns unhealthy with backoff and every session on it
/// must restore onto its pin.
pub(crate) struct RetiringClaudeDoor {
    accounts: Arc<HarnessAccountsRuntime>,
    profile_id: AccountProfileId,
    epoch: DoorEpoch,
}

impl RetiringClaudeDoor {
    pub(crate) fn new(accounts: &Arc<HarnessAccountsRuntime>, spec: &ClaudeLaunchSpec) -> Self {
        Self {
            accounts: accounts.clone(),
            profile_id: spec.profile_id,
            epoch: spec.epoch,
        }
    }
}

impl Drop for RetiringClaudeDoor {
    fn drop(&mut self) {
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
    reports: UnboundedSender<(message_board::SessionRef, String)>,
}

impl SessionUsageObserver for ClaudeUsageForwarder {
    fn usage_observed(&self, session: &message_board::SessionRef, usage_json: &str) {
        if String::from(session.endpoint.endpoint_id.clone()) == self.endpoint_id {
            let _feed_stopped = self.reports.send((session.clone(), usage_json.to_owned()));
        }
    }
}

/// The Claude endpoint's usage feed: each report, with the session that made it,
/// observed against that session's pinned profile until the endpoint retires.
pub(crate) struct ClaudeUsageFeed {
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl ClaudeUsageFeed {
    /// Feed `endpoint_id`'s usage reports into the owner's Claude account health.
    /// The hub has one usage observer; a second endpoint asking gets nothing.
    pub(crate) fn install(
        accounts: &Arc<HarnessAccountsRuntime>,
        owner: PersonId,
        hub: &ProviderSessionEventHub,
        endpoint_id: String,
    ) -> Option<Self> {
        let (reports, received) = unbounded_channel();
        if !hub.install_usage_observer(Arc::new(ClaudeUsageForwarder {
            endpoint_id,
            reports,
        })) {
            tracing::warn!("another usage observer is installed; Claude rate limits are not fed");
            return None;
        }
        let accounts = accounts.clone();
        let machine = accounts.pins.machine.clone();
        Some(Self::spawn(received, machine, move |reporter, report| {
            let (accounts, owner) = (accounts.clone(), owner.clone());
            async move {
                if let Err(error) = accounts
                    .observe_claude_usage_update(&owner, &reporter, &report)
                    .await
                {
                    tracing::warn!(%error, "a Claude usage report could not update its account");
                }
            }
        }))
    }

    /// Observe each report in order. An observation already running finishes; once
    /// stopped, no further report is observed.
    fn spawn<O, F>(
        mut received: UnboundedReceiver<(message_board::SessionRef, String)>,
        machine: MachineId,
        mut observe: O,
    ) -> Self
    where
        O: FnMut(SessionRef, String) -> F + Send + 'static,
        F: Future<Output = ()> + Send,
    {
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    biased;
                    () = stopped.cancelled() => break,
                    next = received.recv() => next,
                };
                let Some((session, report)) = next else { break };
                let Ok(session_id) = String::from(session.session_id).parse() else {
                    tracing::warn!("a Claude usage report named an invalid session");
                    continue;
                };
                let reporter = SessionRef {
                    machine_id: machine.clone(),
                    session_id,
                };
                observe(reporter, report).await;
            }
        });
        Self { stop, task }
    }

    /// Stop observing and wait for the observation in progress, if any, to finish.
    pub(crate) async fn stop(self) {
        self.stop.cancel();
        if let Err(error) = self.task.await {
            tracing::warn!(%error, "the Claude usage feed ended abnormally");
        }
    }
}

#[cfg(test)]
#[path = "claude_account_startup_test.rs"]
mod tests;
