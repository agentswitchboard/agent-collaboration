//! A device sign-in to Codex runs a server of its own in the account's folder, from its
//! first step to its last. For all that time the account's own server does not run.
use super::{codex, while_no_worker_runs};
use crate::{HarnessAccountsRuntime, codex_leftover_server::end_leftover_server};
use codex_account_adapter::{CodexDeviceLogin, socket_path_for};
use router_clock::RuntimeClock;
use std::{sync::Arc, time::Duration};
use switchboard_account_contracts::{
    AccountProfile, AuthProbeResult, CeremonyId, OnboardingChallenge,
};
use switchboard_harness_account_link::Failure;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// How long a person may take to enter the code. Codex ends its own code after that time.
const CODE_LIFETIME: Duration = Duration::from_secs(900);

pub(super) struct CodexDeviceSignIn {
    login: Box<CodexDeviceLogin>,
    /// Dropped when the sign-in is over. Then the account takes work again.
    window: oneshot::Sender<()>,
}

impl CodexDeviceSignIn {
    /// Stop the account's server once it is idle, then start the sign-in. Dropping this ends
    /// the wait.
    pub(super) async fn start(
        runtime: &Arc<HarnessAccountsRuntime>,
        profile: AccountProfile,
        clock: Arc<dyn RuntimeClock>,
        ceremony: CeremonyId,
    ) -> Result<(Self, OnboardingChallenge), Failure> {
        let given_up = CancellationToken::new();
        let waits = given_up.clone().drop_guard();
        let (started, start) = oneshot::channel();
        let runtime = runtime.clone();
        tokio::spawn(async move {
            let login = CodexDeviceLogin::start(
                runtime.homes.clone(),
                profile.clone(),
                runtime.codex_login_executable.clone(),
                clock.clone(),
                ceremony,
                CODE_LIFETIME,
                given_up.cancelled(),
            );
            let change = async {
                let socket = socket_path_for(&runtime.root, profile.profile_id).map_err(codex)?;
                end_leftover_server(&socket, clock.as_ref())
                    .await
                    .map_err(|_| Failure::Busy)?;
                // Given up, it answers only once its program is gone. Until then the account
                // is not free for another sign-in or a server of its own.
                let login = login.await;
                let (window, over) = oneshot::channel();
                let told = started.send(login.map_err(codex).map(|(login, challenge)| {
                    let login = Box::new(login);
                    (Self { login, window }, challenge)
                }));
                match told {
                    Ok(()) => {
                        let _its_window_closed = over.await;
                    }
                    // Nobody waits for it any more.
                    Err(Ok((unwanted, _))) => unwanted.cancel().await,
                    Err(Err(_)) => {}
                }
                Ok(())
            };
            // Whoever waits hears of a change that never ran, because its sender is gone.
            let _told = Box::pin(while_no_worker_runs(&runtime, &profile, &given_up, change)).await;
        });
        let started = start.await.unwrap_or(Err(Failure::Rejected));
        waits.disarm();
        started
    }

    pub(super) async fn cancel(self) {
        let _ = self.login.cancel().await;
        drop(self.window);
    }

    pub(super) async fn finish_until(
        self,
        stop: impl Future<Output = ()>,
    ) -> Result<AuthProbeResult, Failure> {
        let finished = self.login.finish_until(stop).await;
        drop(self.window);
        finished.map_err(|_| Failure::Rejected)
    }
}

#[cfg(test)]
#[path = "codex_device_sign_in_test.rs"]
mod tests;
