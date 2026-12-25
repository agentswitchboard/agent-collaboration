//! One lazy proxy worker for sessions whose durable row predates accounts.
use super::super::{
    ExternalProviderBinding, ManagedDoorSaves, harness_connection::ApprovalInstaller,
};
use collaboration_protocol::ProviderBindingIdentity;
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, atomic::AtomicBool},
    time::Duration,
};
use switchboard_harness_controller::external_provider_supervisor::account_doors::{
    Door, DoorBuilder, EndpointAttachments, LoadTicket, apply_attachments_to_door,
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub(crate) type OlderStart = Arc<
    dyn Fn(
            ProviderBindingIdentity,
        )
            -> futures_util::future::BoxFuture<'static, Result<ExternalProviderBinding, String>>
        + Send
        + Sync,
>;

/// Four pauses (1, 2, 4, 8 s) give a passing fault 15 seconds plus the starts
/// themselves, while bounding the number of failures a waiting caller sees.
const START_ATTEMPTS: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub(in crate::external_provider_supervisor) enum OpenError {
    #[error("{reason}")]
    StartFailed { reason: String },
    #[error("The Claude endpoint has stopped.")]
    Closed,
    #[error("Claude stopped right after it started. Open the session again.")]
    Exited,
    #[error("This Claude session is already loading.")]
    Loading,
}

enum Placement {
    Loading(Arc<()>),
    Ready,
}

#[derive(Default)]
struct State {
    attachments: EndpointAttachments,
    door: Option<Door>,
    sessions: BTreeMap<String, Placement>,
    restart_at: Option<ClockInstant>,
}

impl State {
    fn live(&self) -> Option<Door> {
        self.door
            .as_ref()
            .filter(|door| !door.retirement.is_cancelled())
            .cloned()
    }

    fn exited(&mut self, door: &Door, clock: &dyn RuntimeClock) {
        if self
            .door
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, door))
        {
            self.sessions.clear();
            self.door = None;
            self.restart_at = Some(clock.monotonic_now() + Duration::from_secs(1));
        }
    }
}

pub(in crate::external_provider_supervisor) struct OlderSessionWorker {
    start: Result<OlderStart, String>,
    clock: Arc<dyn RuntimeClock>,
    state: Mutex<State>,
    starting: tokio::sync::Mutex<()>,
    closed: CancellationToken,
    exits: TaskTracker,
    saves: Arc<ManagedDoorSaves>,
    join_failed: Arc<AtomicBool>,
}

impl OlderSessionWorker {
    pub(super) fn new(
        start: Result<OlderStart, String>,
        clock: Arc<dyn RuntimeClock>,
        saves: Arc<ManagedDoorSaves>,
        join_failed: Arc<AtomicBool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            start,
            clock,
            state: Mutex::default(),
            starting: tokio::sync::Mutex::new(()),
            closed: CancellationToken::new(),
            exits: TaskTracker::new(),
            saves,
            join_failed,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(in crate::external_provider_supervisor) fn install(&self, hooks: &EndpointAttachments) {
        let mut state = self.state();
        state.attachments.clone_from(hooks);
        if let Some(door) = state.live() {
            apply_attachments_to_door(hooks, &door);
        }
    }

    pub(in crate::external_provider_supervisor) fn live(&self) -> Option<Door> {
        self.state().live()
    }

    pub(super) fn door_for(&self, id: &str) -> Option<Door> {
        let state = self.state();
        state.sessions.get(id)?;
        state.live()
    }

    pub(in crate::external_provider_supervisor) fn dispatch(
        &self,
        id: &str,
    ) -> Option<Result<(), OpenError>> {
        let state = self.state();
        state.live()?;
        Some(match state.sessions.get(id)? {
            Placement::Loading(_) => Err(OpenError::Loading),
            Placement::Ready => Ok(()),
        })
    }

    pub(in crate::external_provider_supervisor) fn close_session(&self, id: &str) -> bool {
        self.state().sessions.remove(id).is_some()
    }

    async fn pause(&self, until: ClockInstant) -> Result<(), OpenError> {
        tokio::select! {
            biased;
            () = self.closed.cancelled() => Err(OpenError::Closed),
            () = self.clock.sleep_until(until) => Ok(()),
        }
    }

    async fn launch(
        &self,
        builder: &DoorBuilder,
        approvals: ApprovalInstaller,
    ) -> Result<Door, OpenError> {
        let start = self
            .start
            .as_ref()
            .map_err(|reason| OpenError::StartFailed {
                reason: reason.clone(),
            })?;
        let mut attempt = 1;
        loop {
            if self.closed.is_cancelled() {
                return Err(OpenError::Closed);
            }
            match start(builder.identity.clone()).await {
                Ok(binding) => return Ok(builder.build(binding.into_controller(approvals, None))),
                Err(reason) if attempt == START_ATTEMPTS => {
                    return Err(OpenError::StartFailed {
                        reason: format!(
                            "Claude could not start for this older session: {reason}. Check the Claude program and its configuration, then open the session again."
                        ),
                    });
                }
                Err(_) => {
                    let delay = Duration::from_secs(1 << (attempt - 1));
                    self.pause(self.clock.monotonic_now() + delay).await?;
                    attempt += 1;
                }
            }
        }
    }

    async fn ensure_started(
        self: &Arc<Self>,
        builder: &DoorBuilder,
        approvals: ApprovalInstaller,
    ) -> Result<(), OpenError> {
        let restart_at = {
            let mut state = self.state();
            if let Some(door) = state.door.clone() {
                if !door.retirement.is_cancelled() {
                    return Ok(());
                }
                state.exited(&door, self.clock.as_ref());
            }
            state.restart_at
        };
        if let Some(at) = restart_at
            && at > self.clock.monotonic_now()
        {
            self.pause(at).await?
        }
        let door = self.launch(builder, approvals).await?;
        self.saves.register(&door);
        {
            let mut state = self.state();
            if !self.closed.is_cancelled() {
                apply_attachments_to_door(&state.attachments, &door);
                state.restart_at = None;
                state.door = Some(door.clone());
                let weak = Arc::downgrade(self);
                let saves = self.saves.clone();
                let failed = self.join_failed.clone();
                self.exits.spawn(async move {
                    door.retirement.cancelled().await;
                    if let Some(worker) = weak.upgrade() {
                        worker.state().exited(&door, worker.clock.as_ref());
                    }
                    saves.retire(door, &failed).await;
                });
                return Ok(());
            }
        }
        self.saves.retire(door, &self.join_failed).await;
        Err(OpenError::Closed)
    }

    pub(in crate::external_provider_supervisor) async fn load(
        self: &Arc<Self>,
        id: &str,
        builder: &DoorBuilder,
        approvals: ApprovalInstaller,
    ) -> Result<Option<LoadTicket>, OpenError> {
        let _start = self.starting.lock().await;
        if self.closed.is_cancelled() {
            return Err(OpenError::Closed);
        }
        self.ensure_started(builder, approvals).await?;
        let mut state = self.state();
        if self.closed.is_cancelled() {
            return Err(OpenError::Closed);
        }
        if state.live().is_none() {
            return Err(OpenError::Exited);
        }
        match state.sessions.get(id) {
            Some(Placement::Ready) => return Ok(None),
            Some(Placement::Loading(_)) => return Err(OpenError::Loading),
            None => {}
        }
        let attempt = Arc::new(());
        state
            .sessions
            .insert(id.to_owned(), Placement::Loading(attempt.clone()));
        let pending = PendingLoad {
            worker: Arc::downgrade(self),
            id: id.to_owned(),
            attempt,
        };
        Ok(Some(Box::new(move || pending.confirm())))
    }

    #[cfg(test)]
    pub(in crate::external_provider_supervisor) fn repeat_exit_for_test(&self, door: &Door) {
        self.state().exited(door, self.clock.as_ref());
    }

    pub(super) async fn shutdown(&self) {
        self.closed.cancel();
        // An in-flight start registers and retires its own discarded worker.
        let _start = self.starting.lock().await;
        if let Some(door) = self.live() {
            door.retirement.cancel()
        }
        self.exits.close();
        self.exits.wait().await;
    }
}

impl Drop for OlderSessionWorker {
    fn drop(&mut self) {
        if let Some(door) = self.state().door.take() {
            door.retirement.cancel();
        }
    }
}

struct PendingLoad {
    worker: Weak<OlderSessionWorker>,
    id: String,
    attempt: Arc<()>,
}

impl PendingLoad {
    fn current(&self, state: &State) -> bool {
        matches!(state.sessions.get(&self.id),Some(Placement::Loading(attempt)) if Arc::ptr_eq(attempt,&self.attempt))
    }

    fn confirm(self) -> Result<(), String> {
        if let Some(worker) = self.worker.upgrade() {
            let mut state = worker.state();
            if self.current(&state) && state.live().is_some() {
                state.sessions.insert(self.id.clone(), Placement::Ready);
                return Ok(());
            }
        }
        Err("Claude stopped while loading the older session. Open the session again.".to_owned())
    }
}

impl Drop for PendingLoad {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.upgrade() {
            let mut state = worker.state();
            if self.current(&state) {
                state.sessions.remove(&self.id);
            }
        }
    }
}
