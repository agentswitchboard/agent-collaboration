use crate::service::{Delivery, Service};
use central_link_protocol::{
    LinkCallRefusal, MacWorkRpc, harness_accounts_mac_rpc::HarnessMachineTarget,
};
use std::time::Duration;
use switchboard_message_system::{
    CallEnding, CallNotReached, CentralWorkOutcome as Outcome,
    harness_accounts::AccountRegistration,
};

// Five attempts cover a transient disruption without waking a silent Central forever.
pub(crate) const MAX_ATTEMPTS: u32 = 5;

pub(crate) fn backoff(failures: u32) -> Option<Duration> {
    (1..MAX_ATTEMPTS)
        .contains(&failures)
        .then(|| Duration::from_secs(1 << (failures - 1)))
}

fn classify<T>(outcome: Outcome<T>) -> Delivery<T> {
    match outcome {
        Outcome::Answered(body) => Delivery::Reply(body),
        Outcome::RefusedByLink(_)
        | Outcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. }) => Delivery::Reconnect,
        Outcome::RefusedByCentral(LinkCallRefusal::CentralFault) => {
            Delivery::Retry("Central fault")
        }
        Outcome::NotReached(CallNotReached::LaneFull) => Delivery::Retry("Central lane full"),
        Outcome::RefusedByCentral(_) | Outcome::NotReached(CallNotReached::InvalidFrame) => {
            Delivery::Stop
        }
        Outcome::AnswerLost(ending) | Outcome::NotReached(CallNotReached::Ended(ending)) => {
            match ending {
                CallEnding::InvalidFrame => Delivery::Stop,
                CallEnding::Deadline => Delivery::Retry("Central answer deadline expired"),
                CallEnding::WriterWindowElapsed => Delivery::Retry("Central write window elapsed"),
                CallEnding::CallerCancelled => Delivery::Retry("Central call cancelled"),
                CallEnding::CarrierClosed(_)
                | CallEnding::TransportLost
                | CallEnding::EnrollmentEnded(_)
                | CallEnding::DeliveryConsumerStalled
                | CallEnding::SettingsChanged
                | CallEnding::Shutdown
                | CallEnding::DriverDropped => Delivery::Reconnect,
            }
        }
    }
}
/// Keep transient retries on one physical link. Registration change and shutdown
/// are selected by the owner of the link or report future.
pub(crate) async fn retry_on_link<T, F: Future<Output = (Delivery<T>, bool)>>(
    clock: &dyn router_clock::RuntimeClock,
    mut attempt: impl FnMut() -> F,
    lost: &mut bool,
    mut activity: tokio::sync::watch::Receiver<()>,
    mut changes: Option<tokio::sync::watch::Receiver<Option<AccountRegistration>>>,
) -> Delivery<T> {
    let mut failures = 0;
    loop {
        let (result, unknown) = attempt().await;
        *lost |= unknown;
        if !matches!(result, Delivery::Retry(_)) {
            return result;
        }
        failures += 1;
        let wait = async {
            if let Some(pause) = backoff(failures) {
                clock.sleep_for(pause).await;
                true
            } else {
                tracing::warn!(
                    attempts = failures,
                    "Central did not answer. Waiting for link activity to retry"
                );
                activity.borrow_and_update();
                failures = 0;
                activity.changed().await.is_ok()
            }
        };
        let awake = if let Some(receiver) = changes.as_mut() {
            tokio::select! {
                _ = receiver.changed() => return Delivery::Reconnect,
                awake = wait => awake,
            }
        } else {
            wait.await
        };
        if !awake {
            return Delivery::Reconnect;
        }
    }
}

impl Service {
    pub(crate) fn work_activity(
        &self,
        link: &AccountRegistration,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        self.central.get()?.subscribe_work_activity(&link.link)
    }

    pub(crate) async fn send<R: MacWorkRpc<Target = HarnessMachineTarget>>(
        &self,
        link: &AccountRegistration,
        body: R::Request,
    ) -> (Delivery<R::Reply>, bool) {
        let Some(port) = self.central.get() else {
            return (Delivery::Reconnect, false);
        };
        let deadline = self.clock.monotonic_now() + Duration::from_secs(20);
        let result = port
            .call_on::<R>(&link.link, link.target.clone(), body, deadline)
            .await;
        let lost = matches!(result, Outcome::AnswerLost(_));
        (classify(result), lost)
    }
    pub(crate) async fn report<R>(
        &self,
        body: R::Request,
        authority_lapsed: impl Fn(&R::Reply) -> bool,
    ) -> Option<(R::Reply, bool)>
    where
        R: MacWorkRpc<Target = HarnessMachineTarget>,
        R::Request: Clone,
    {
        let mut ready = self.ready.subscribe();
        let mut lost = false;

        loop {
            let link = ready.borrow_and_update().clone();
            let Some(link) = link else {
                ready.changed().await.ok()?;
                continue;
            };
            let Some(activity) = self.work_activity(&link) else {
                ready.changed().await.ok()?;
                continue;
            };
            let ending = retry_on_link(
                self.clock.as_ref(),
                || self.send::<R>(&link, body.clone()),
                &mut lost,
                activity,
                Some(ready.clone()),
            )
            .await;
            match ending {
                Delivery::Reply(reply) if !authority_lapsed(&reply) => return Some((reply, lost)),
                Delivery::Reply(_) | Delivery::Reconnect => {
                    ready.changed().await.ok()?;
                }
                Delivery::Stop | Delivery::Retry(_) => {
                    tracing::error!("account report refused");
                    return None;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "reports_test.rs"]
mod tests;
