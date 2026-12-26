//! A single organization claim. Only a successfully written answer or a
//! physical alarm can drive the private pass runner.
use super::due_drain_machine::{
    DueDrainEffect as Effect, DueDrainEvent as Event, DueDrainMachine, DueDrainState,
    DueDrainWakeId as WakeId,
};
use super::{EngineHost, FleetEngine, RunningPass};
use central_engine_model::{DueBatchPolicy, EngineTime, next_five_minute_mark};
use central_storage::{AlarmPublication, EngineAlarmPlan, SqlValue, Statement, StoreFailure};
use fleet_contracts::{AlarmNotPublished, AlarmResult, EventCompletion};
use fleet_runtime_ports::{CentralStore, workspace_decode_error::corrupt};
use std::sync::{Arc, Mutex, PoisonError};

#[must_use]
pub struct Answer<T> {
    pub answer: T,
    pub after_reply: Option<AfterReply>,
}

impl<T> Answer<T> {
    pub fn plain(answer: T) -> Self {
        Self {
            answer,
            after_reply: None,
        }
    }
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Answer<U> {
        Answer {
            answer: f(self.answer),
            after_reply: self.after_reply,
        }
    }
}

/// The fallback has been checked. Dropping this value leaves the alarm in charge.
///
/// ```compile_fail
/// fn duplicate(value: fleet_engine::AfterReply) {
///     let first = value;
///     let second = value;
/// }
/// ```
#[must_use]
pub struct AfterReply {
    id: WakeId,
    turns: Option<fleet_runtime::ReplyTurns>,
    binding: Arc<()>,
    #[cfg(feature = "test-support")]
    pending: Option<fleet_runtime::PendingReplyDrain>,
}

impl AfterReply {
    #[cfg(feature = "test-support")]
    pub fn observed(mut self, pending: fleet_runtime::PendingReplyDrain) -> Self {
        self.pending = Some(pending);
        self
    }

    pub fn with_turns(mut self, turns: fleet_runtime::ReplyTurns) -> Self {
        self.turns = Some(turns);
        self
    }
}

/// A physical alarm is consumed once, including on publication failure.
#[must_use]
pub struct FiredAlarm(Arc<()>);

/// The host keeps this handle beside its alarm callback. A new owner cannot
/// drive an existing organization, even with an identical clock or wake ID.
#[derive(Default)]
pub struct AlarmOwner(Arc<()>);
impl AlarmOwner {
    pub fn drain(&self) -> DueDrain {
        DueDrain {
            binding: self.0.clone(),
            ..Default::default()
        }
    }
    pub fn fired(&self) -> FiredAlarm {
        FiredAlarm(self.0.clone())
    }
}

/// The state machine, its events and its pass permits are private.
///
/// ```compile_fail
/// use fleet_engine::machine_event_engine::due_batch_execution::due_drain_machine::DueDrainEvent;
/// ```
/// ```compile_fail
/// async fn bypass<H: fleet_engine::EngineHost>(engine:&fleet_engine::FleetEngine<'_, H>) {
///     engine.run_due_batch(todo!(),todo!(),todo!(),todo!()).await;
/// }
/// ```
#[derive(Default)]
pub struct DueDrain {
    state: Mutex<DueDrainState>,
    binding: Arc<()>,
    resumed: futures_util::task::AtomicWaker,
}

impl DueDrain {
    fn step(&self, event: Event) -> Result<Option<Effect>, AlarmNotPublished> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (next, effects) = DueDrainMachine::reduce(&state, event)
            .map_err(|_| failed(corrupt("engine.due_drain")))?;
        *state = next;
        drop(state);
        if matches!(event, Event::ReplyAccepted(_) | Event::AlarmFired(_)) {
            self.resumed.wake();
        }
        Ok(effects.into_iter().next())
    }

    async fn pending_discovery(&self) {
        std::future::poll_fn(|context| {
            self.resumed.register(context.waker());
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.pending_discovery().is_some() {
                std::task::Poll::Ready(())
            } else {
                std::task::Poll::Pending
            }
        })
        .await
    }
}

struct Claim<'a> {
    drain: &'a DueDrain,
    id: WakeId,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        // A cancelled drive has no executor for a transfer. All writers have
        // already armed durable cover, so the next admission can claim again.
        let mut state = self
            .drain
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.owner() == Some(self.id) {
            while let Some(id) = state.owner() {
                let Ok((next, _)) = DueDrainMachine::reduce(&state, Event::HandoffDropped(id))
                else {
                    break;
                };
                *state = next;
            }
        }
    }
}

fn failed(failure: StoreFailure) -> AlarmNotPublished {
    AlarmNotPublished { failure }
}

impl<Host: EngineHost> FleetEngine<'_, Host> {
    fn wake_id(&self) -> WakeId {
        WakeId(self.host_id_source().new_id())
    }

    #[cfg(feature = "test-support")]
    pub fn fixture_alarm(&self) -> FiredAlarm {
        FiredAlarm(self.0.drain().binding.clone())
    }

    #[cfg(feature = "test-support")]
    async fn record_entry(&self) {
        self.0.record_engine_completion_entry();
        self.engine_test_pause_points()
            .reached_central(fleet_runtime::PausePoint::EngineCompletionEntered)
            .await;
    }

    pub async fn prepare_reply(&self) -> Option<AfterReply> {
        #[cfg(feature = "test-support")]
        self.record_entry().await;
        match self.confirm_cover().await {
            Ok(true) => Some(AfterReply {
                id: self.wake_id(),
                turns: None,
                binding: self.0.drain().binding.clone(),
                #[cfg(feature = "test-support")]
                pending: None,
            }),
            Ok(false) => None,
            Err(error) => {
                self.observe_alarm_not_published(error.failure);
                None
            }
        }
    }

    pub async fn confirm_cover(&self) -> Result<bool, AlarmNotPublished> {
        if !self.0.organization_is_provisioned().await.map_err(failed)? {
            self.publish_engine_alarm(EngineAlarmPlan::Clear).await?;
            return Ok(false);
        }
        let inputs = self
            .central_store()
            .engine_alarm_inputs()
            .await
            .map_err(failed)?;
        let Some(due) = inputs.earliest_on_grid_due_unix_millis else {
            return Ok(false);
        };
        let now = self.current_engine_time().map_err(failed)?;
        let wanted = if due <= now.timestamp_millis() {
            next_five_minute_mark(now)
                .ok()
                .map(|at| at.timestamp_millis())
        } else {
            Some(due)
        };
        let stored = self
            .central_store()
            .published_alarm()
            .await
            .map_err(failed)?;
        let covered = !self.central_store().alarm_waits_for_publication()
            && stored
                .zip(wanted)
                .is_some_and(|(at, needed)| at > now && at.timestamp_millis() <= needed);
        if !covered && let Err(error) = self.publish_engine_alarm(EngineAlarmPlan::Recompute).await
        {
            if !self.0.publication_retry_owned() {
                return Err(error);
            }
            self.observe_alarm_not_published(error.failure);
        }
        // Without a representable fallback, preserve the post-commit failure
        // receipt. The native alarm owner observes it through the watch.
        if wanted.is_none() {
            return Err(failed(StoreFailure::AlarmUnpublishable {
                reason: central_storage::AlarmPublicationFailure::NoLaterGridMark,
            }));
        }
        self.0.has_due_candidate(now, due).await.map_err(failed)
    }

    pub async fn reply_accepted(&self, reply: AfterReply) {
        #[cfg(feature = "test-support")]
        self.due_batch_state().record_reply_accepted();
        let AfterReply {
            id,
            turns,
            binding,
            #[cfg(feature = "test-support")]
                pending: _pending,
        } = reply;
        if !Arc::ptr_eq(&binding, &self.0.drain().binding) {
            self.observe_alarm_not_published(corrupt("engine.reply_owner"));
            return;
        }
        drop(turns);
        let result = async {
            let drain = self.0.drain();
            let Some(Effect::ScheduleHandoff(_)) = drain.step(Event::ReplyAccepted(id))? else {
                return Ok(());
            };
            let owner = Claim { drain, id };
            #[cfg(feature = "test-support")]
            self.engine_test_pause_points()
                .reached_central(fleet_runtime::PausePoint::BeforeDeferredDueWork)
                .await;
            self.drive_claim(owner, drain.step(Event::HandoffStarted(id))?)
                .await
                .map(|_| ())
        }
        .await;
        if let Err(error) = result {
            self.observe_alarm_not_published(error.failure);
        }
    }

    pub async fn alarm_fired(
        &self,
        alarm: FiredAlarm,
    ) -> Result<EventCompletion, AlarmNotPublished> {
        #[cfg(feature = "test-support")]
        self.record_entry().await;
        if !Arc::ptr_eq(&alarm.0, &self.0.drain().binding) {
            return Err(failed(corrupt("engine.alarm_owner")));
        }
        let result = self.restore_and_drive(self.wake_id()).await;
        if let Err(error) = &result {
            self.observe_alarm_not_published(error.failure.clone());
        }
        result
    }

    async fn restore_and_drive(&self, id: WakeId) -> Result<EventCompletion, AlarmNotPublished> {
        let provisioned = self.0.organization_is_provisioned().await.map_err(failed)?;
        // The firing consumed the old alarm. Even if another owner holds the
        // claim, the platform must see an error when replacement fails.
        let publication = self
            .publish_engine_alarm(if provisioned {
                EngineAlarmPlan::Recompute
            } else {
                EngineAlarmPlan::Clear
            })
            .await?;
        if provisioned && !matches!(publication, AlarmPublication::Cleared) {
            let drain = self.0.drain();
            let first = drain.step(Event::AlarmFired(id))?;
            if matches!(first, Some(Effect::RunPass(_))) {
                return self.drive_claim(Claim { drain, id }, first).await;
            }
        }
        Ok(EventCompletion {
            publication,
            work: AlarmResult::default(),
        })
    }

    async fn drive_claim(
        &self,
        mut owner: Claim<'_>,
        mut step: Option<Effect>,
    ) -> Result<EventCompletion, AlarmNotPublished> {
        let mut work = AlarmResult::default();
        let mut publication = Ok(AlarmPublication::Unchanged);
        let mut first_failure = None;
        let mut waiting = Vec::new();
        let mut last_pass_start = None;
        while let Some(effect) = step {
            let event = match effect {
                Effect::RunPass(permit) => {
                    #[cfg(feature = "test-support")]
                    self.due_batch_state().record_discovery_start();
                    let id = permit.wake_id;
                    #[cfg(feature = "test-support")]
                    let pass_number = permit.pass.number();
                    last_pass_start = None;
                    let event = match self.discovery().await {
                        Ok(Some((now, horizon))) => {
                            last_pass_start = Some(now);
                            let pass = RunningPass::new(now);
                            let (done, event) = FleetEngine(self.0, Some(&pass))
                                .run_due_batch(now, horizon, &pass, permit)
                                .await;
                            work += done;
                            waiting = pass.busy();
                            if !waiting.is_empty()
                                && matches!(
                                    event,
                                    Event::ShortPassFinished(_) | Event::FullPassMadeNoProgress(_)
                                )
                            {
                                Event::UnitSetAside(id)
                            } else {
                                event
                            }
                        }
                        Ok(None) => Event::ShortPassFinished(id),
                        Err(error) => {
                            first_failure.get_or_insert(failed(error));
                            Event::DrainFaulted(id)
                        }
                    };
                    #[cfg(feature = "test-support")]
                    {
                        self.engine_test_pause_points().pass_finished();
                        self.engine_test_pause_points()
                            .reached_engine(
                                fleet_runtime::PausePoint::BeforeDueContinuation,
                                &pass_number.to_string(),
                            )
                            .await;
                    }
                    event
                }
                Effect::AwaitRelease(id) => {
                    use futures_util::StreamExt;
                    #[cfg(feature = "test-support")]
                    self.engine_test_pause_points()
                        .reached_engine(
                            fleet_runtime::PausePoint::BeforeDueContinuation,
                            "waiting_for_turn",
                        )
                        .await;
                    let mut signals = waiting
                        .drain(..)
                        .map(fleet_runtime::BusyTurn::released)
                        .collect::<futures_util::stream::FuturesUnordered<_>>();
                    // A competing reply or alarm can bring unrelated new work.
                    // Rediscover under this same budget. The turn slot still
                    // fences the original unit until its own writer releases it.
                    let _ = futures_util::future::select(
                        signals.next(),
                        std::pin::pin!(owner.drain.pending_discovery()),
                    )
                    .await;
                    Event::TurnReleased(id)
                }
                Effect::YieldToHost(id) => {
                    #[cfg(feature = "test-support")]
                    self.engine_test_pause_points()
                        .reached_central(fleet_runtime::PausePoint::BeforeDueContinuation)
                        .await;
                    match self.0.yield_pass().await {
                        Ok(()) => Event::HostYielded(id),
                        Err(error) => {
                            first_failure.get_or_insert(failed(error));
                            Event::HostYieldFailed(id)
                        }
                    }
                }
                Effect::PublishDurableAlarm(id) => {
                    #[cfg(feature = "test-support")]
                    self.engine_test_pause_points()
                        .reached_central(fleet_runtime::PausePoint::BeforeDueAlarmPublication)
                        .await;
                    publication = self.publish_engine_alarm(EngineAlarmPlan::Recompute).await;
                    if let Err(error) = &publication {
                        first_failure.get_or_insert(error.clone());
                    } else if let Some(start) = last_pass_start.take() {
                        match self.work_became_due(start).await {
                            Ok(true) => {
                                owner.drain.step(Event::WorkBecameDue(self.wake_id()))?;
                            }
                            Ok(false) => {}
                            Err(error) => {
                                first_failure.get_or_insert(failed(error));
                            }
                        }
                    }
                    Event::AlarmPublicationSettled(id)
                }
                Effect::TransferHandoff { next, .. } => {
                    owner.id = next;
                    Event::HandoffStarted(next)
                }
                Effect::ReleaseClaim(_) => break,
                Effect::ScheduleHandoff(_) => return Err(failed(corrupt("engine.due_handoff"))),
            };
            if matches!(event, Event::DrainFaulted(_) | Event::HostYieldFailed(_)) {
                // A fault leaves recovery to the alarm or another external event.
                last_pass_start = None;
            }
            step = owner.drain.step(event)?;
        }
        if let Some(error) = first_failure {
            return Err(error);
        }
        Ok(EventCompletion {
            work,
            publication: publication?,
        })
    }

    // Each transfer caused by this read starts the next discovery at a
    // later time. The open lower bound excludes everything the last pass
    // already saw, so even an overdue failed item cannot spin the drain.
    async fn work_became_due(&self, start: EngineTime) -> Result<bool, StoreFailure> {
        let end = self.current_engine_time()?.timestamp_millis();
        let start = start.timestamp_millis();
        if end <= start {
            return Ok(false);
        }
        let millis = |value| {
            central_storage::SafeInteger::new(value)
                .map(SqlValue::Integer)
                .map_err(|_| corrupt("engine.due_interval"))
        };
        let found = self
            .central_store()
            .read(Statement {
                sql: include_str!("../queries/read_newly_due.sql"),
                args: vec![
                    SqlValue::Text(crate::central_queries::grid_tags()?),
                    millis(start)?,
                    millis(end)?,
                ],
            })
            .await?;
        Ok(!found.rows.is_empty())
    }

    async fn discovery(&self) -> Result<Option<(EngineTime, EngineTime)>, StoreFailure> {
        if !self.0.organization_is_provisioned().await? {
            return Ok(None);
        }
        let now = self.current_engine_time()?;
        let horizon = now
            .checked_add_signed(DueBatchPolicy::DEFAULT.look_ahead)
            .filter(|at| central_engine_model::supported_time(*at))
            .ok_or(StoreFailure::AlarmUnpublishable {
                reason: central_storage::AlarmPublicationFailure::NowOutOfRange,
            })?;
        Ok(Some((now, horizon)))
    }
}
