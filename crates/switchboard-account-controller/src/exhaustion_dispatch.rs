#![deny(clippy::wildcard_enum_match_arm)]
use crate::{RenderedExhaustionNotice, format_exhaustion_notice};
use std::{collections::BTreeMap, sync::Mutex};
use switchboard_account_contracts::{
    AccountProfileId, AccountRouterHookEvent as Event, AccountRouterHookPort,
    AdapterPortError as Error, ExhaustionEpisodeId, ExhaustionScope,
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
    // A session can also be another affected session's parent.
    Session(SessionRef),
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Window {
    Pool(ExhaustionEpisodeId),
    Pinned(SessionRef, AccountProfileId, Option<i64>),
}
type Key = (ExhaustionScope, Window, Recipient);
enum Delivery {
    Sending(std::sync::Arc<()>),
    Delivered,
}

pub struct ExhaustionDispatch<R> {
    machine: MachineId,
    routes: R,
    deliveries: Mutex<BTreeMap<Key, Delivery>>,
}

// A recovery can retire the window while a write is pending. An old writer
// must never release or complete a new writer's claim.
struct Claim<'a> {
    deliveries: &'a Mutex<BTreeMap<Key, Delivery>>,
    key: Key,
    ticket: std::sync::Arc<()>,
}
impl Claim<'_> {
    fn settle(&self, delivered: bool) {
        if let Ok(mut map) = self.deliveries.lock()
            && let Some(Delivery::Sending(ticket)) = map.get(&self.key)
            && std::sync::Arc::ptr_eq(ticket, &self.ticket)
        {
            if delivered {
                map.insert(self.key.clone(), Delivery::Delivered);
            } else {
                map.remove(&self.key);
            }
        }
    }
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.settle(false);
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
    async fn send(
        &self,
        delegate: &SessionRef,
        recipient: Recipient,
        window: &Window,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        let key = (notice.scope.clone(), window.clone(), recipient);
        let ticket = std::sync::Arc::new(());
        {
            let mut map = self.deliveries.lock().map_err(|_| Error::Unavailable)?;
            match map.get(&key) {
                Some(Delivery::Delivered) => return Ok(()),
                Some(Delivery::Sending(_)) => return Err(Error::Unavailable),
                None => {
                    map.insert(key.clone(), Delivery::Sending(ticket.clone()));
                }
            }
        }
        let claim = Claim {
            deliveries: &self.deliveries,
            key,
            ticket,
        };
        match &claim.key.2 {
            Recipient::Human(session) => self.routes.human(session, notice),
            Recipient::Session(target) => {
                let outcome = if target.machine_id == self.machine {
                    self.routes.local(target, notice).await
                } else {
                    LocalDelivery::NotHere
                };
                match outcome {
                    LocalDelivery::Failed => return Err(Error::Unavailable),
                    LocalDelivery::Delivered => {}
                    LocalDelivery::NotHere if target == delegate => return Ok(()),
                    LocalDelivery::NotHere => self.routes.remote(delegate, target, notice).await?,
                }
            }
        }
        claim.settle(true);
        Ok(())
    }
    async fn deliver(
        &self,
        delegate: &SessionRef,
        window: &Window,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        if delegate.machine_id != self.machine || notice.scope.machine_id != self.machine {
            return Err(Error::Unavailable);
        }
        let agent = self
            .send(
                delegate,
                Recipient::Session(delegate.clone()),
                window,
                notice,
            )
            .await;
        let recipient = match self.routes.parent_of(delegate).await? {
            DelegateParent::Human => Recipient::Human(delegate.clone()),
            DelegateParent::Session(parent) if parent == *delegate => return agent,
            DelegateParent::Session(parent) => Recipient::Session(parent),
        };
        agent.and(self.send(delegate, recipient, window, notice).await)
    }
    async fn dispatch(&self, event: Event) -> Result<(), Error> {
        self.routes.observe(&event);
        match &event {
            Event::PoolRecovered {
                episode_id, scope, ..
            } => self
                .deliveries
                .lock()
                .map_err(|_| Error::Unavailable)?
                .retain(|(pool, window, _), _| {
                    pool != scope || matches!(window, Window::Pool(id) if id != episode_id)
                }),
            Event::AccountSignedIn { profile_id, .. } => self
                .deliveries
                .lock()
                .map_err(|_| Error::Unavailable)?
                .retain(
                    |(_, window, _), _| !matches!(window, Window::Pinned(_, id, _) if id == profile_id),
                ),
            Event::AllAccountsExhausted {
                episode_id,
                affected_sessions,
                ..
            } => {
                let notice = format_exhaustion_notice(&event).ok_or(Error::Unavailable)?;
                let window = Window::Pool(*episode_id);
                let mut result = Ok(());
                for delegate in affected_sessions {
                    result = result.and(self.deliver(delegate, &window, &notice).await);
                }
                return result;
            }
            Event::SessionPinnedAccountExhausted {
                session,
                profile_id,
                reset_at_ms,
                failover_headroom_available,
                ..
            } => {
                let notice = format_exhaustion_notice(&event).ok_or(Error::Unavailable)?;
                let window = Window::Pinned(session.clone(), *profile_id, *reset_at_ms);
                {
                    let mut map = self.deliveries.lock().map_err(|_| Error::Unavailable)?;
                    // A complete pool refusal already addresses this session and parent.
                    if !failover_headroom_available
                        && map.keys().any(|(scope, key, recipient)| {
                            scope == &notice.scope
                                && matches!(key, Window::Pool(_))
                                && matches!(recipient, Recipient::Session(id) if id == session)
                        })
                    {
                        return Ok(());
                    }
                    map.retain(|(_, prior, _), _| {
                        !matches!(prior, Window::Pinned(agent, profile, _) if agent == session && profile == profile_id && prior != &window)
                    });
                }
                return self.deliver(session, &window, &notice).await;
            }
            Event::AccountNeedsSignIn { .. } | Event::AccountFailoverTriggered { .. } => {}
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
