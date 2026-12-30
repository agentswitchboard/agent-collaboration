use std::{
    collections::BTreeSet,
    future::{Future, pending},
    path::PathBuf,
    sync::Arc,
};

use futures_util::{FutureExt as _, StreamExt as _, future::BoxFuture, stream::FuturesUnordered};
use router_clock::RuntimeClock;
use state_machine_core::{EventTag as _, StateMachine as _, StateTag as _};
use switchboard_central_link::link_policy::LinkStatus;
use switchboard_credentials_store::{CREDENTIALS_DATABASE, load_or_create_machine_id_with_clock};
use switchboard_link_lease::{DiscoverySource, LeaseWorkerExit};
use switchboard_machine_enrollment::{
    CredentialStore, EnrollmentContext, EnrollmentEnd, EnrollmentKey, EnrollmentMetadata,
    MachineId, RefreshSource, SignInDeployment,
};
use switchboard_machine_enrollment_store::{EnrollmentWorkerExit, MachineEnrollmentStore};
use switchboard_message_custody::recipient_sessions::RecipientSessionDirectory;
use tokio::sync::{mpsc, watch};

use crate::{
    ActiveEnrollment, Effect, EnrollmentId, EnrollmentPair, Event, Fault, Front, FrontRefusal,
    Generation, MessageSystemEvents, MessageSystemObservation, Metadata, ReadId, State,
    StopBudgets, StopTarget, Supervisor, UnitPiece,
};
use crate::{
    central_work_port::{CentralWorkPort, WorkCallContext, WorkLinkEnrollment},
    message_front::{ForwardingMessageFront, FrontPublication},
    message_unit::{
        EnrollmentLinkDriver, MessageUnit, MessageUnitBuildError, OwnedLinkTask, UnitBuildInputs,
        UnitLinkInputs,
    },
    stop_part::stop_part,
};

/// Root paths for one Router's persistent message and credential data.
#[derive(Clone)]
pub struct MessageRoots {
    pub(crate) state: PathBuf,
    pub(crate) secrets: PathBuf,
}

impl MessageRoots {
    #[must_use]
    pub fn new(state: PathBuf, secrets: PathBuf) -> Self {
        Self { state, secrets }
    }

    /// The Router key seals both enrollment credentials and session bindings.
    #[must_use]
    pub fn secrets_root(&self) -> &std::path::Path {
        &self.secrets
    }
}

/// Join evidence available when the Supervisor releases its inputs.
#[derive(Debug, Eq, PartialEq)]
pub enum CloseReport {
    Closed,
    ClosedWithOutstanding { pieces: BTreeSet<StopTarget> },
    InterpreterLost,
}

pub(crate) struct MessageInputs {
    pub(crate) roots: MessageRoots,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) recipients: Arc<dyn RecipientSessionDirectory>,
    pub(crate) events: MessageSystemEvents,
}

const STOP_BUDGETS: StopBudgets = StopBudgets {
    driver: std::time::Duration::from_secs(5),
    custody: std::time::Duration::from_secs(5),
    settings: std::time::Duration::from_secs(2),
    lease_adapter: std::time::Duration::from_secs(5),
    enrollment_store: std::time::Duration::from_secs(5),
};

pub(crate) struct OpenedEnrollment {
    pub(crate) machine_id: MachineId,
    pub(crate) store: MachineEnrollmentStore,
    changes: watch::Receiver<u64>,
}

impl OpenedEnrollment {
    pub(crate) fn new(machine_id: MachineId, store: MachineEnrollmentStore) -> Self {
        let changes = store.subscribe_enrollment_changes();
        Self {
            machine_id,
            store,
            changes,
        }
    }
}

pub(crate) struct Interpreter<Discovery, Refresh, Driver, Store> {
    link: Option<(
        EnrollmentPair,
        UnitLinkInputs<Discovery, Refresh, Driver, Store>,
    )>,
    pub(crate) inputs: MessageInputs,
    pub(crate) front: FrontPublication,
    pub(crate) status: watch::Sender<MessageSystemObservation>,
    machine_changes: crate::machine_change_notice_driver::MachineChangeNoticePort,
    work_context: watch::Sender<WorkCallContext>,
    pub(crate) events: mpsc::UnboundedSender<Event>,
    pub(crate) queue: mpsc::UnboundedReceiver<Event>,
    link_publication: watch::Sender<LinkStatus>,
    link_status: watch::Receiver<LinkStatus>,
    enrollment: Option<OpenedEnrollment>,
    stored_ending: Option<(EnrollmentKey, EnrollmentEnd)>,
    unit: Option<(Generation, MessageUnit)>,
    timer: Option<BoxFuture<'static, ReadId>>,
    exits: FuturesUnordered<BoxFuture<'static, Option<Event>>>,
    stops: FuturesUnordered<BoxFuture<'static, ()>>,
}

impl<Discovery, Refresh, Driver, Store, Run> Interpreter<Discovery, Refresh, Driver, Store>
where
    Discovery: DiscoverySource + Clone + 'static,
    Refresh: RefreshSource + 'static,
    Store: CredentialStore + 'static,
    Driver: Fn(EnrollmentLinkDriver) -> Run + Clone + Send + Sync + 'static,
    Run: Future<Output = ()> + Send + 'static,
{
    pub(crate) fn new(
        inputs: MessageInputs,
        front: FrontPublication,
        status: watch::Sender<MessageSystemObservation>,
        events: mpsc::UnboundedSender<Event>,
        queue: mpsc::UnboundedReceiver<Event>,
        enrollment: Option<OpenedEnrollment>,
        initial: &State,
    ) -> (Self, CentralWorkPort) {
        let (link_publication, link_status) = watch::channel(LinkStatus::NotEnrolled);
        let (work_context, work_updates) = watch::channel(WorkCallContext {
            supervisor: initial.clone(),
            lane: None,
            stored_ending: None,
            ended_enrollment: None,
            enrollment_store: None,
        });
        let central_calls = CentralWorkPort::new(work_updates, link_status.clone());
        let interpreter = Self {
            machine_changes: central_calls.changes.clone(),
            link: None,
            inputs,
            front,
            status,
            work_context,
            events,
            queue,
            link_publication,
            link_status,
            enrollment,
            stored_ending: None,
            unit: None,
            timer: None,
            exits: FuturesUnordered::new(),
            stops: FuturesUnordered::new(),
        };
        if let Some(enrollment) = &interpreter.enrollment {
            interpreter.observe_store_exit(enrollment.store.clone());
        }
        (interpreter, central_calls)
    }

    pub(crate) async fn run(
        mut self,
        mut supervisor: Supervisor,
        mut effects: Vec<Effect>,
        build: impl Fn(
            &UnitBuildInputs,
        ) -> Result<
            UnitLinkInputs<Discovery, Refresh, Driver, Store>,
            MessageUnitBuildError,
        >,
    ) -> CloseReport {
        loop {
            for effect in effects {
                self.apply(effect, supervisor.state(), &build).await;
            }
            self.publish_status(supervisor.state());
            match supervisor.state() {
                State::Closed => return CloseReport::Closed,
                State::ClosedWithOutstanding { pieces } => {
                    return CloseReport::ClosedWithOutstanding {
                        pieces: pieces.clone(),
                    };
                }
                State::Observing { .. }
                | State::Opening { .. }
                | State::Running { .. }
                | State::Quiescing(_)
                | State::Faulted { .. } => {}
            }
            effects = loop {
                let event = tokio::select! {
                    biased;
                    event = self.queue.recv() => event,
                    read = timer_fired(&mut self.timer) => {
                        self.timer = None;
                        if supervisor.wants_metadata_read(read) {
                            let metadata = self.read_metadata().await;
                            let _ = self.events.send(Event::MetadataObserved { read, metadata });
                        }
                        None
                    }
                    () = enrollment_changed(&mut self.enrollment) => Some(Event::EnrollmentMayHaveChanged),
                    exited = self.exits.next(), if !self.exits.is_empty() => exited.flatten(),
                    _ = self.stops.next(), if !self.stops.is_empty() => None,
                    _ = self.link_status.changed() => {
                        self.publish_status(supervisor.state());
                        None
                    }
                };
                if let Some(event) = event {
                    if matches!(event, Event::Close)
                        && let Some((_, link)) = self.link.take()
                    {
                        link.refresh_owner.shutdown().await;
                    }
                    let ending_read = match &event {
                        Event::MetadataObserved {
                            metadata: Metadata::Ended { key, why },
                            ..
                        } => Some(Some((key.clone(), *why))),
                        Event::MetadataObserved {
                            metadata: Metadata::Empty | Metadata::Active(_),
                            ..
                        } => Some(None),
                        _ => None,
                    };
                    let tag = event.event_tag();
                    match Supervisor::transition(&supervisor, event) {
                        Ok((next, effects)) => {
                            if let Some(ending) = ending_read {
                                self.stored_ending = ending;
                            }
                            supervisor = next;
                            self.publish_work_context(supervisor.state());
                            break effects;
                        }
                        Err(refused) => tracing::debug!(
                            event = tag,
                            state = supervisor.state_tag(),
                            ?refused,
                            "Supervisor refused message system event"
                        ),
                    }
                }
            };
        }
    }

    async fn build_unit(
        &mut self,
        pair: EnrollmentPair,
        inputs: UnitBuildInputs,
        prepare: &impl Fn(
            &UnitBuildInputs,
        ) -> Result<
            UnitLinkInputs<Discovery, Refresh, Driver, Store>,
            MessageUnitBuildError,
        >,
    ) -> Result<MessageUnit, MessageUnitBuildError> {
        // The opened store and machine are fixed for this interpreter's lifetime.
        if self.link.as_ref().is_none_or(|(held, _)| *held != pair) {
            if let Some((_, previous)) = self.link.take() {
                previous.refresh_owner.shutdown().await;
            }
            let mut link = prepare(&inputs)?;
            link.refresh_owner = link
                .refresh_owner
                .with_rotation_supervisor(tokio::runtime::Handle::current());
            self.link = Some((pair, link));
        }
        let (_, link) = self
            .link
            .as_ref()
            .ok_or(MessageUnitBuildError::SignInClient)?;
        MessageUnit::assemble(
            inputs,
            UnitLinkInputs {
                discovery: link.discovery.clone(),
                refresh_owner: link.refresh_owner.clone(),
                run_driver: link.run_driver.clone(),
            },
        )
        .await
    }

    async fn apply(
        &mut self,
        effect: Effect,
        state: &State,
        build: &impl Fn(
            &UnitBuildInputs,
        ) -> Result<
            UnitLinkInputs<Discovery, Refresh, Driver, Store>,
            MessageUnitBuildError,
        >,
    ) {
        match effect {
            Effect::ScheduleMetadataRead { read, after } => {
                let clock = self.inputs.clock.clone();
                let deadline = clock.monotonic_now().after(after);
                self.timer = Some(
                    async move {
                        clock.sleep_until(deadline).await;
                        read
                    }
                    .boxed(),
                );
            }
            Effect::StartUnit {
                generation,
                pair,
                retired_enrollments,
            } => {
                self.publish_status(state);
                self.unit = None;
                self.link_publication.send_replace(LinkStatus::NotEnrolled);
                let event = match self.unit_inputs(&pair, retired_enrollments) {
                    Some(inputs) => match self.build_unit(pair, inputs, build).await {
                        Ok(unit) => {
                            self.observe_unit_exits(generation, &unit);
                            self.unit = Some((generation, unit));
                            Event::BuildFinished { generation }
                        }
                        Err(error) => {
                            tracing::error!(
                                generation = generation.0.get(),
                                ?error,
                                "Message unit build failed"
                            );
                            Event::BuildFailed { generation }
                        }
                    },
                    None => {
                        tracing::error!(
                            generation = generation.0.get(),
                            reason = "missing_inputs",
                            "Message unit build failed"
                        );
                        Event::BuildFailed { generation }
                    }
                };
                let _ = self.events.send(event);
            }
            Effect::StopAndJoin { target, budget } => {
                let unit = match target {
                    StopTarget::Unit { generation, .. } => self
                        .unit
                        .as_ref()
                        .filter(|(current, _)| *current == generation)
                        .map(|(_, unit)| unit),
                    StopTarget::EnrollmentStore => None,
                };
                self.stops.push(stop_part(
                    target,
                    budget,
                    unit,
                    self.enrollment.as_ref().map(|opened| &opened.store),
                    self.inputs.clock.clone(),
                    self.events.clone(),
                ));
            }
            Effect::PublishFront(front) => {
                let door = match front {
                    Front::Refusing(reason) => Err(reason),
                    Front::Forwarding(requested) => {
                        match (self.unit.as_ref(), self.enrollment.as_ref()) {
                            (Some((held, unit)), Some(enrollment)) if *held == requested => {
                                Ok(ForwardingMessageFront {
                                    calls: unit.front.clone(),
                                    machine_id: enrollment.machine_id.clone(),
                                })
                            }
                            (held, _) => {
                                tracing::error!(
                                    class = "forwarding_generation_mismatch",
                                    requested_generation = requested.0.get(),
                                    held_generation = ?held.map(|(generation, _)| generation.0.get()),
                                    "Mac message system could not publish the Supervisor's forwarding front"
                                );
                                Err(FrontRefusal::CouldNotStart)
                            }
                        }
                    }
                };
                let _ = self.front.send_replace(door);
            }
            Effect::ReportFault(fault) => match fault {
                Fault::DifferentPair { pinned, observed } => tracing::warn!(
                    class = "different_enrollment_pair",
                    ?pinned,
                    ?observed,
                    "Mac message system supervisor fault"
                ),
                Fault::BuildFailed { generation } => tracing::warn!(
                    class = "build_failed",
                    generation = generation.0.get(),
                    "Mac message system supervisor fault"
                ),
                Fault::PieceExited { generation, piece } => tracing::warn!(
                    class = "piece_exited",
                    generation = generation.0.get(),
                    ?piece,
                    "Mac message system supervisor fault"
                ),
                Fault::EnrollmentStoreExited => tracing::warn!(
                    class = "enrollment_store_exited",
                    "Mac message system supervisor fault"
                ),
                Fault::StopTimedOut { target } => tracing::warn!(
                    class = "stop_timed_out",
                    ?target,
                    "Mac message system supervisor fault"
                ),
            },
            Effect::ReleaseInputs => self.queue.close(),
        }
    }

    fn publish_status(&self, state: &State) {
        let status = MessageSystemObservation::project(
            state,
            &self.link_status.borrow(),
            self.stored_ending.as_ref().map(|(_, cause)| *cause),
        );
        #[cfg(all(feature = "test-support", debug_assertions))]
        if self
            .inputs
            .events
            .status_publication_hold
            .as_ref()
            .is_some_and(|hold| hold.withhold(status))
        {
            return;
        }
        self.status.send_if_modified(|published| {
            if *published == status {
                return false;
            }
            *published = status;
            true
        });
    }

    fn publish_work_context(&self, state: &State) {
        let lane = match (state.front(), self.unit.as_ref()) {
            (Front::Forwarding(requested), Some((held, unit))) if requested == *held => {
                Some(unit.central_calls.clone())
            }
            _ => None,
        };
        let enrollment_store = lane
            .as_ref()
            .and(self.enrollment.as_ref())
            .map(|opened| opened.store.clone());
        self.work_context.send_replace(WorkCallContext {
            supervisor: state.clone(),
            lane,
            stored_ending: self.stored_ending.as_ref().map(|(_, cause)| *cause),
            enrollment_store,
            ended_enrollment: self.stored_ending.as_ref().and_then(|(key, _)| {
                Some(WorkLinkEnrollment {
                    machine_id: key.machine_id.clone(),
                    organization_id: key.organization_id.to_string().try_into().ok()?,
                    enrollment_id: key.enrollment_id.to_string().try_into().ok()?,
                })
            }),
        });
    }

    async fn read_metadata(&mut self) -> Metadata {
        if self.enrollment.is_none() {
            let root = &self.inputs.roots.state;
            let clock = &self.inputs.clock;
            let Ok(machine_id) = load_or_create_machine_id_with_clock(
                root,
                clock.as_ref(),
                clock.utc_now().timestamp_millis(),
            )
            .await
            else {
                return Metadata::ReadFailed;
            };
            let Ok(store) = MachineEnrollmentStore::open(
                &root.join(CREDENTIALS_DATABASE),
                switchboard_machine_enrollment_store::KeychainDataKeyCustody::production(
                    self.inputs.roots.secrets.clone(),
                ),
                machine_id.clone(),
                clock.clone(),
            )
            .await
            else {
                return Metadata::ReadFailed;
            };
            self.observe_store_exit(store.clone());
            self.enrollment = Some(OpenedEnrollment::new(machine_id, store));
        }
        let Some(opened) = &self.enrollment else {
            return Metadata::ReadFailed;
        };
        match opened.store.read_metadata().await {
            Ok(EnrollmentMetadata::Empty) => Metadata::Empty,
            Ok(EnrollmentMetadata::Ended { key, why, .. })
                if key.machine_id == opened.machine_id =>
            {
                Metadata::Ended { key, why }
            }
            Ok(EnrollmentMetadata::Ended { .. }) => Metadata::ReadFailed,
            Ok(EnrollmentMetadata::Active {
                key, deployment, ..
            }) => {
                let active = (|| {
                    let organization = key.organization_id.to_string().parse().ok()?;
                    let enrollment = key.enrollment_id.to_string().parse().ok()?;
                    let pair =
                        EnrollmentPair::new(organization, deployment.origin().clone()).ok()?;
                    Some(ActiveEnrollment { pair, enrollment })
                })();
                active.map_or(Metadata::ReadFailed, Metadata::Active)
            }
            Err(_) => Metadata::ReadFailed,
        }
    }

    fn unit_inputs(
        &self,
        pair: &EnrollmentPair,
        retired_enrollments: BTreeSet<EnrollmentId>,
    ) -> Option<UnitBuildInputs> {
        let opened = self.enrollment.as_ref()?;
        let deployment = SignInDeployment::new(pair.deployment().parse().ok()?).ok()?;
        let organization_id = pair.organization().to_string().parse().ok()?;
        let excluded = retired_enrollments
            .into_iter()
            .map(|id| id.to_string().parse())
            .collect::<Result<_, _>>()
            .ok()?;
        Some(UnitBuildInputs {
            root: self.inputs.roots.state.clone(),
            store: opened.store.clone(),
            context: EnrollmentContext {
                machine_id: opened.machine_id.clone(),
                organization_id,
                deployment,
            },
            excluded,
            clock: self.inputs.clock.clone(),
            recipients: self.inputs.recipients.clone(),
            custody_events: self.inputs.events.custody.clone(),
            session_proofs: self.inputs.events.session_proofs.clone(),
            notice_port: self
                .inputs
                .events
                .notice_for_machine
                .as_ref()
                .map(|build| build(&opened.machine_id)),
            wake_delivery: self
                .inputs
                .events
                .wake_delivery
                .as_ref()
                .map(|build| build(&opened.machine_id)),
            schedule_executor: self.inputs.events.schedule_executor.clone(),
            approval_link: self.inputs.events.approval_link.clone(),
            remote_create_executor: self.inputs.events.remote_create_executor.clone(),
            approval_notice_delivery: self.inputs.events.approval_notice_delivery.clone(),
            machine_changes: self.machine_changes.clone(),
            session_admission_approved: self.inputs.events.session_admission_approved.clone(),
            outbox_store: self.inputs.events.outbox_store.clone(),
            ticket_authority: self.inputs.events.ticket_authority.clone(),
            link_status: self.link_publication.clone(),
        })
    }

    fn observe_store_exit(&self, store: MachineEnrollmentStore) {
        self.exits.push(
            async move {
                let exit = store.worker_exit().await;
                tracing::info!(?exit, "Enrollment store worker exited");
                match exit {
                    Ok(EnrollmentWorkerExit::Requested) => None,
                    Ok(EnrollmentWorkerExit::Autonomous) | Err(_) => {
                        Some(Event::EnrollmentStoreExited)
                    }
                }
            }
            .boxed(),
        );
    }

    fn observe_unit_exits(&self, generation: Generation, unit: &MessageUnit) {
        self.exits
            .push(task_exit(generation, UnitPiece::Driver, &unit.driver));
        self.exits
            .push(task_exit(generation, UnitPiece::Settings, &unit.settings));
        let custody = unit.custody.clone();
        self.exits.push(
            async move {
                custody.admission_stopped().await;
                Some(Event::PieceExited {
                    generation,
                    piece: UnitPiece::Custody,
                })
            }
            .boxed(),
        );
        let lease = unit.lease.clone();
        self.exits.push(
            async move {
                match lease.worker_exit().await {
                    LeaseWorkerExit::Stopped => None,
                    exit @ (LeaseWorkerExit::Failed(_) | LeaseWorkerExit::Unconfirmed) => {
                        tracing::error!(
                            generation = generation.0.get(),
                            ?exit,
                            "Message unit lease worker failed"
                        );
                        Some(Event::PieceExited {
                            generation,
                            piece: UnitPiece::LeaseAdapter,
                        })
                    }
                }
            }
            .boxed(),
        );
    }
}

pub(crate) fn start_supervisor() -> (Supervisor, Vec<Effect>) {
    Supervisor::new(STOP_BUDGETS)
}

async fn timer_fired(timer: &mut Option<BoxFuture<'static, ReadId>>) -> ReadId {
    match timer {
        Some(timer) => timer.await,
        None => pending().await,
    }
}

async fn enrollment_changed(enrollment: &mut Option<OpenedEnrollment>) {
    if let Some(opened) = enrollment
        && opened.changes.changed().await.is_ok()
    {
        return;
    }
    pending().await
}

fn task_exit(
    generation: Generation,
    piece: UnitPiece,
    task: &OwnedLinkTask,
) -> BoxFuture<'static, Option<Event>> {
    let joined = task.joined.clone();
    let requested = task.stop.subscribe();
    async move {
        joined.await;
        (!*requested.borrow()).then_some(Event::PieceExited { generation, piece })
    }
    .boxed()
}
