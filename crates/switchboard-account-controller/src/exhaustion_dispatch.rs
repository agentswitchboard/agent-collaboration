#![deny(clippy::wildcard_enum_match_arm)]
use crate::{RenderedExhaustionNotice, format_exhaustion_notice};
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountRouterHookEvent as Event, AccountRouterHookPort, AdapterPortError as Error,
    ExhaustionEpisodeId,
};
use workspace_ids::{MachineId, SessionRef};

pub enum DelegateParent {
    Session(SessionRef),
    Human,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalDelivery {
    Delivered,
    NotHere,
    Failed,
}

pub trait ExhaustionRoutes: Send + Sync {
    fn parent_of(
        &self,
        delegate: &SessionRef,
    ) -> impl Future<Output = Result<DelegateParent, Error>> + Send;
    fn local(
        &self,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> impl Future<Output = LocalDelivery> + Send;
    fn remote(
        &self,
        sender: &SessionRef,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn human(&self, delegate: &SessionRef, notice: &RenderedExhaustionNotice);
    fn observe(&self, event: &Event);
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Recipient {
    Human(SessionRef),
    Parent(SessionRef),
}
type Key = (ExhaustionEpisodeId, Recipient);
#[derive(Clone, Copy, PartialEq)]
enum Delivery {
    Sending,
    Delivered,
}

pub struct ExhaustionDispatch<R> {
    machine: MachineId,
    routes: R,
    deliveries: Mutex<BTreeMap<Key, Delivery>>,
}

// Cancellation releases the claim. A concurrent retry must not race the writer.
struct Claim<'a> {
    deliveries: &'a Mutex<BTreeMap<Key, Delivery>>,
    key: Key,
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.deliveries.lock()
            && map.get(&self.key) == Some(&Delivery::Sending)
        {
            map.remove(&self.key);
        }
    }
}
impl<R: ExhaustionRoutes> ExhaustionDispatch<R> {
    pub fn new(machine: MachineId, routes: R) -> Self {
        Self {
            machine,
            routes,
            deliveries: Mutex::default(),
        }
    }
    async fn deliver(
        &self,
        delegate: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        if delegate.machine_id != self.machine || notice.scope.machine_id != self.machine {
            return Err(Error::Unavailable);
        }
        let recipient = match self.routes.parent_of(delegate).await? {
            DelegateParent::Human => Recipient::Human(delegate.clone()),
            DelegateParent::Session(parent) if parent == *delegate => return Ok(()),
            DelegateParent::Session(parent) => Recipient::Parent(parent),
        };
        let key = (notice.episode_id, recipient);
        {
            let mut map = self.deliveries.lock().map_err(|_| Error::Unavailable)?;
            match map.get(&key) {
                Some(Delivery::Delivered) => return Ok(()),
                Some(Delivery::Sending) => return Err(Error::Unavailable),
                None => {
                    map.insert(key.clone(), Delivery::Sending);
                }
            }
        }
        let claim = Claim {
            deliveries: &self.deliveries,
            key,
        };
        match &claim.key.1 {
            Recipient::Human(session) => self.routes.human(session, notice),
            Recipient::Parent(parent) => {
                let outcome = if parent.machine_id == self.machine {
                    self.routes.local(parent, notice).await
                } else {
                    LocalDelivery::NotHere
                };
                match outcome {
                    LocalDelivery::Failed => return Err(Error::Unavailable),
                    LocalDelivery::Delivered => {}
                    LocalDelivery::NotHere => self.routes.remote(delegate, parent, notice).await?,
                }
            }
        }
        if let Some(entry) = self
            .deliveries
            .lock()
            .map_err(|_| Error::Unavailable)?
            .get_mut(&claim.key)
        {
            *entry = Delivery::Delivered;
        }
        Ok(())
    }
    async fn dispatch(&self, event: Event) -> Result<(), Error> {
        self.routes.observe(&event);
        match &event {
            Event::PoolRecovered { episode_id, .. } => self
                .deliveries
                .lock()
                .map_err(|_| Error::Unavailable)?
                .retain(|(episode, _), _| episode != episode_id),
            Event::AllAccountsExhausted {
                affected_sessions, ..
            } => {
                let notice = format_exhaustion_notice(&event).ok_or(Error::Unavailable)?;
                let mut answer = Ok(());
                for delegate in affected_sessions {
                    if let Err(err) = self.deliver(delegate, &notice).await {
                        answer = Err(err);
                    }
                }
                return answer;
            }
            Event::AccountNeedsSignIn { .. }
            | Event::AccountSignedIn { .. }
            | Event::SessionPinnedAccountExhausted { .. }
            | Event::AccountFailoverTriggered { .. } => {}
        }
        Ok(())
    }
}

impl<R: ExhaustionRoutes> AccountRouterHookPort for ExhaustionDispatch<R> {
    async fn emit(&self, event: Event) -> Result<(), Error> {
        self.dispatch(event).await
    }
}

#[cfg(test)]
#[path = "exhaustion_dispatch_test.rs"]
mod tests;
