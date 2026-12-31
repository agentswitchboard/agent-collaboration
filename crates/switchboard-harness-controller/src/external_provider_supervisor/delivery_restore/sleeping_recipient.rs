//! Coordinate automatic loads for sleeping recipients across notice and wake visits.
use super::{
    ExternalProviderSupervisor,
    restore_outcome::{
        ProviderSessionLoadOutcome as Load, ProviderSessionLoadRejection as Rejection, load_result,
    },
};
use collaboration_protocol::SessionRef;
use futures_util::future::BoxFuture;
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use router_clock::ClockInstant;
use std::time::Duration;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use switchboard_session_store_contracts::{SavedSessionCommand, SessionDesiredState};
use tokio::sync::watch;
use workspace_ids::{MachineId, SessionRef as MailSession};

pub struct LocalRecipient {
    pub machine: MachineId,
    pub target: SessionRef,
}

#[derive(Debug)]
pub struct LookupFailed;

pub trait SleepingRecipientPort: Send + Sync {
    fn lookup<'a>(
        &'a self,
        session: &'a MailSession,
    ) -> BoxFuture<'a, Result<Option<LocalRecipient>, LookupFailed>>;
    fn desired_state<'a>(
        &'a self,
        session: &'a MailSession,
    ) -> BoxFuture<'a, Result<Option<SessionDesiredState>, LookupFailed>>;
    fn load<'a>(&'a self, target: &'a SessionRef) -> BoxFuture<'a, Load>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ManagedRecipient {
    Live(SessionRef),
    Other,
    Closed,
    CannotSteer,
    Missing,
    Waiting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepingDelivery {
    Notice,
    Wake,
    Steer,
}

const REFUSAL_COOLDOWN: Duration = Duration::from_secs(120);

enum Visit {
    Running(watch::Receiver<Option<ManagedRecipient>>),
    RejectedUntil(ClockInstant),
}

#[derive(Default)]
pub(super) struct SleepingSessionLoader {
    visits: Mutex<HashMap<SessionRef, Visit>>,
}

impl ExternalProviderSupervisor {
    pub async fn sleeping_recipient(
        &self,
        ports: Arc<dyn SleepingRecipientPort>,
        session: &MailSession,
        delivery: SleepingDelivery,
    ) -> ManagedRecipient {
        use ManagedRecipient::{CannotSteer, Closed, Other, Waiting};
        let target = match ports.lookup(session).await {
            Ok(Some(row)) if row.machine == session.machine_id => row.target,
            Ok(None) => return Other,
            _ => return Waiting,
        };
        if !self.has_binding(&target.endpoint) {
            return Other;
        }
        let saved = match self.inner.store.lock().await.session_record(&target).await {
            Ok(Some(row)) => row.desired_state,
            Ok(None) => return Other,
            Err(_) => return Waiting,
        };
        let command = match delivery {
            SleepingDelivery::Notice => SavedSessionCommand::Prompt,
            SleepingDelivery::Wake | SleepingDelivery::Steer => SavedSessionCommand::Wake,
        };
        match ports.desired_state(session).await {
            Ok(state) if state.unwrap_or(saved).authorize(command).is_err() => return Closed,
            Err(_) => return Waiting,
            Ok(_) => {}
        }
        if self
            .owner_session_snapshot(&target)
            .is_some_and(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::Live { .. }))
        {
            return ManagedRecipient::Live(target);
        }
        if delivery == SleepingDelivery::Steer {
            return CannotSteer;
        }
        let Some(mut result) = self
            .inner
            .sleeping_sessions
            .join_or_start(self, ports, target)
        else {
            return Waiting;
        };
        result
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|r| r.clone())
            .unwrap_or(Waiting)
    }
}

impl SleepingSessionLoader {
    // The supervisor holds the task and its lease even if every visit expires.
    fn join_or_start(
        &self,
        owner: &ExternalProviderSupervisor,
        ports: Arc<dyn SleepingRecipientPort>,
        target: SessionRef,
    ) -> Option<watch::Receiver<Option<ManagedRecipient>>> {
        let mut visits = self.visits.lock().unwrap_or_else(PoisonError::into_inner);
        match visits.get(&target) {
            Some(Visit::Running(result)) if result.has_changed().is_ok() => {
                return Some(result.clone());
            }
            Some(Visit::RejectedUntil(until)) if owner.clock().monotonic_now() < *until => {
                return None;
            }
            _ => {}
        }
        let (tx, result) = watch::channel(None);
        visits.insert(target.clone(), Visit::Running(result.clone()));
        let supervisor = owner.clone();
        owner.inner.operation_tasks.spawn(async move {
            let outcome = tokio::select! {
                biased;
                () = supervisor.inner.central_registration_stop.cancelled() => None,
                outcome = ports.load(&target) => Some(outcome),
            };
            let rejected = matches!(outcome, Some(Load::Rejected { .. }));
            let recipient = outcome.map_or(ManagedRecipient::Waiting, |load| {
                ManagedRecipient::after_load(target.clone(), load)
            });
            let mut visits = supervisor
                .inner
                .sleeping_sessions
                .visits
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if rejected {
                // Later automatic visits wait without replaying a stale refusal.
                // Explicit loads use the ordinary load turn and bypass this map.
                let now = supervisor.clock().monotonic_now();
                visits.retain(
                    |_, visit| !matches!(visit, Visit::RejectedUntil(until) if *until <= now),
                );
                visits.insert(target, Visit::RejectedUntil(now.after(REFUSAL_COOLDOWN)));
            } else {
                visits.remove(&target);
            }
            tx.send_replace(Some(recipient));
        });
        Some(result)
    }
}

impl ManagedRecipient {
    fn after_load(target: SessionRef, outcome: Load) -> Self {
        match outcome {
            Load::Ready | Load::AlreadyLoaded => Self::Live(target),
            Load::LiveElsewhere | Load::MissingRecord => Self::Other,
            Load::ClosedWhileLoading { .. } => Self::Closed,
            failure => {
                let missing = matches!(
                    failure,
                    Load::Rejected {
                        reason: Rejection::SessionNotFound { .. },
                        ..
                    }
                );
                if let Err(detail) = load_result(failure) {
                    tracing::warn!(reason=%detail.reason,"could not restore the managed recipient");
                }
                if missing {
                    Self::Missing
                } else {
                    Self::Waiting
                }
            }
        }
    }

    pub fn for_notice<T>(self, not_open: T, waiting: T) -> Result<SessionRef, T> {
        match self {
            Self::Live(target) => Ok(target),
            Self::Other | Self::Closed => Err(not_open),
            Self::CannotSteer | Self::Missing | Self::Waiting => Err(waiting),
        }
    }

    pub fn for_wake<Run, Refusal>(
        self,
        resolve: impl FnOnce() -> Result<Option<(SessionRef, Run)>, Refusal>,
        replies: WakeReplies<Refusal>,
    ) -> Result<Option<(SessionRef, Run)>, Refusal> {
        match self {
            Self::Live(expected) => match resolve()? {
                Some((target, run)) if target == expected => Ok(Some((target, run))),
                _ => Err(replies.waiting),
            },
            Self::Other => Ok(None),
            Self::Closed => Err(replies.closed),
            Self::Missing => Err(replies.missing),
            Self::CannotSteer => Err(replies.cannot_steer),
            Self::Waiting => Err(replies.waiting),
        }
    }
}

pub struct WakeReplies<T> {
    pub closed: T,
    pub missing: T,
    pub cannot_steer: T,
    pub waiting: T,
}
