use crate::service::Service;
use central_link_protocol::{LinkCallRefusal, MacWorkRpc, harness_accounts_mac_rpc::*};
use std::time::Duration;
use switchboard_message_system::{
    CallEnding, CallNotReached, CentralWorkOutcome as Outcome,
    harness_accounts::AccountRegistration,
};

pub(crate) enum Delivery<T> {
    Reply(T),
    Retry,
    Reconnect,
    Stop,
}
pub(crate) fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.min(4)).min(15))
}

fn classify<T>(outcome: Outcome<T>) -> Delivery<T> {
    match outcome {
        Outcome::Answered(body) => Delivery::Reply(body),
        Outcome::RefusedByLink(_)
        | Outcome::RefusedByCentral(LinkCallRefusal::AuthorityLapsed { .. }) => Delivery::Reconnect,
        Outcome::RefusedByCentral(LinkCallRefusal::CentralFault)
        | Outcome::NotReached(CallNotReached::LaneFull) => Delivery::Retry,
        Outcome::RefusedByCentral(_) | Outcome::NotReached(CallNotReached::InvalidFrame) => {
            Delivery::Stop
        }
        Outcome::AnswerLost(ending) | Outcome::NotReached(CallNotReached::Ended(ending)) => {
            match ending {
                CallEnding::InvalidFrame => Delivery::Stop,
                CallEnding::Deadline
                | CallEnding::WriterWindowElapsed
                | CallEnding::CallerCancelled => Delivery::Retry,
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
    mut changes: Option<tokio::sync::watch::Receiver<Option<AccountRegistration>>>,
) -> Delivery<T> {
    let mut failures = 0;
    loop {
        let (result, unknown) = attempt().await;
        *lost |= unknown;
        if !matches!(result, Delivery::Retry) {
            return result;
        }
        let wait = clock.sleep_for(backoff(failures));
        if let Some(receiver) = changes.as_mut() {
            tokio::select! {
                _=receiver.changed()=>return Delivery::Reconnect,
                ()=wait=>{}
            }
        } else {
            wait.await;
        }
        failures = failures.saturating_add(1);
    }
}

impl Service {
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
            let ending = retry_on_link(
                self.clock.as_ref(),
                || self.send::<R>(&link, body.clone()),
                &mut lost,
                Some(ready.clone()),
            )
            .await;
            match ending {
                Delivery::Reply(reply) if !authority_lapsed(&reply) => return Some((reply, lost)),
                Delivery::Reply(_) | Delivery::Reconnect => {
                    ready.changed().await.ok()?;
                }
                Delivery::Stop | Delivery::Retry => {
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
