//! Adopt the provider ID before releasing a provisional create.

#[path = "session_owner_door_create_reply.rs"]
mod create_reply;

use super::SessionOwnerDoor;
use super::recovery::{CallsStopGuard, run_supervised_attempt};
use crate::session_authority::ReservationHandle;
use crate::session_authority::{ProviderLaunchRegistration, RegistrationFailure};
use crate::session_mcp_token_port::PendingCreateTokenGuard;
use crate::session_owner_task::{
    OwnerCallerWakes, OwnerCompletionPort, OwnerTaskError, SessionOwnerPorts,
};
use crate::{
    provider_session_setup::session_work_roots::ProviderWorkRoots,
    session_owner_execution::SessionOwnerExecution,
    session_owner_lifecycle_reports::{BoundSessionHarness, LifecycleObservationScope},
};
use collaboration_protocol::{EndpointRef, OperationId, SessionId, SessionRef};
use create_reply::CreateOpeningReply;
use provider_session_machines::session_refusal_answers::effect_in_progress_answer;
use provider_session_machines::{
    EffectiveProviderSettings, ProviderSettingsCatalog,
    harness_lifecycle::{
        AcceptedRunSettings, ActivationRefusal, ActivationSetup, CreateAttempt,
        CreatedSettingsFailure, CreatedSetupFact, HarnessSessionId, Held, InvalidRequestedSetting,
        OpenAttempt, OpenRequest, OpenSetup, OpeningFailure, PermissionModeReport,
        RequestedProviderSettings,
    },
    session_lifecycle_machine::LoadAttempt,
    session_owner::{
        CreateOutcome, CreateProgress, CreatedSessionFacts, OwnerAddress, OwnerEffect, OwnerEvent,
        PublicationBatch, RemoteEffect, RunAttempt, SessionOwnerCommand, SessionOwnerRefusal,
        SessionOwnerRejection, SessionWireRequest,
    },
};
use session_event_model::ProviderSettingFailureReason;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type AdoptedOwner = (SessionRef, Arc<super::SessionOwnerAddress>, CallsStopGuard);
type PreparedCreate = Result<CreatePreparation, OwnerCreateFailure>;

enum CreatePreparation {
    Opened,
    Configured(Box<OwnerCreateReport>),
}

pub struct OwnerCreateReport {
    pub session: HarnessSessionId,
    pub effective_settings: EffectiveProviderSettings,
    pub permission_mode: PermissionModeReport,
    pub settings_failure: Option<CreatedSettingsFailure<ProviderSettingFailureReason>>,
}

impl OwnerCreateReport {
    /// A partial start only confirms the settings the harness explicitly applied.
    pub(crate) fn confirmed_selection(
        &self,
        selected_model: bool,
        selected_effort: bool,
    ) -> (Option<String>, Option<String>) {
        use provider_session_machines::ProviderSettingKind::{Effort, Model};
        let confirmed = |kind, effective: &Option<String>| match &self.settings_failure {
            Some(CreatedSettingsFailure::Invalid(_)) => None,
            Some(CreatedSettingsFailure::Partial { applied, .. }) => applied
                .iter()
                .find(|setting| setting.kind == kind)
                .map(|setting| setting.value.clone()),
            None => effective.clone(),
        };
        let model = if selected_model {
            confirmed(Model, &self.effective_settings.model)
        } else {
            None
        };
        let effort = if selected_effort {
            confirmed(Effort, &self.effective_settings.effort)
        } else {
            None
        };
        (model, effort)
    }
}

pub enum OwnerCreateFailure {
    TransportUnavailable,
    Operation(String),
    Opening(OpeningFailure),
    Activation {
        reason: ActivationRefusal,
        session: HarnessSessionId,
        permission_mode: PermissionModeReport,
    },
    ClosedAfterInvalidSetting(InvalidRequestedSetting),
    Registration(RegistrationFailure),
    RegistrationBeforeLaunch(RegistrationFailure),
}

type CreationReply = (
    Result<OwnerCreateReport, OwnerCreateFailure>,
    Option<crate::session_store_lane::SessionStoreTicket>,
);

struct ProvisionalCreate {
    registered_selection: Option<RequestedProviderSettings>,
    selection_write: Option<crate::session_store_lane::SessionStoreTicket>,
    reservation: Option<std::sync::Weak<dyn ReservationHandle>>,
    door: std::sync::Weak<SessionOwnerDoor>,
    endpoint: EndpointRef,
    operation: OperationId,
    input: Option<(OpenSetup, RequestedProviderSettings)>,
    work_roots: ProviderWorkRoots,
    bound: Option<BoundSessionHarness>,
    prepared: Arc<Mutex<Option<PreparedCreate>>>,
    rebase: Option<PublicationBatch>,
    settings: Option<OwnerCreateReport>,
    adopted: Option<SessionOwnerExecution>,
    adoption: Option<oneshot::Sender<AdoptedOwner>>,
    response: Option<oneshot::Sender<CreationReply>>,
    stop: CancellationToken,
    configuring: Option<CancellationToken>,
    registration: Option<ProviderLaunchRegistration>,
    mcp_token_custody: Option<PendingCreateTokenGuard>,
}

impl SessionOwnerDoor {
    #[cfg(any(test, feature = "test-support"))]
    pub fn provisional_snapshots_for_test(
        &self,
        operation: &OperationId,
    ) -> Option<tokio::sync::watch::Receiver<super::SessionSnapshot>> {
        self.registry
            .provisional_owner(operation)
            .map(|owner| owner.handle.snapshots())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn create_with_harness(
        self: &Arc<Self>,
        endpoint: EndpointRef,
        operation: OperationId,
        setup: OpenSetup,
        requested: RequestedProviderSettings,
        work_roots: ProviderWorkRoots,
    ) -> Result<OwnerCreateReport, OwnerCreateFailure> {
        self.create_with_registration(
            endpoint, operation, setup, requested, work_roots, None, None, None,
        )
        .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "provisional create receives explicit launch setup, registration, and Hop 1 token custody"
    )]
    pub(crate) async fn create_with_registration(
        self: &Arc<Self>,
        endpoint: EndpointRef,
        operation: OperationId,
        setup: OpenSetup,
        requested: RequestedProviderSettings,
        work_roots: ProviderWorkRoots,
        registration: Option<ProviderLaunchRegistration>,
        mcp_token_custody: Option<PendingCreateTokenGuard>,
        reservation: Option<std::sync::Weak<dyn ReservationHandle>>,
    ) -> Result<OwnerCreateReport, OwnerCreateFailure> {
        // A create can adopt its session after retirement starts. Count it before
        // checking retirement so the save wait cannot miss its last publications.
        let session_task = self.session_tasks.token();
        if self.retired.is_cancelled() {
            return Err(OwnerCreateFailure::TransportUnavailable);
        }
        let correlation = Uuid::parse_str(operation.as_str())
            .map_err(|_| OwnerCreateFailure::Operation("invalid create identity".to_owned()))?;
        let launch = self
            .registry
            .begin_create(operation.clone(), self.connection)
            .map_err(|error| OwnerCreateFailure::Operation(error.to_string()))?;
        let command = SessionOwnerCommand::Create {
            operation: correlation,
        };
        let owner = launch.owner;
        let admitted = owner
            .handle
            .try_submit(owner.address, command)
            .map_err(|_| OwnerCreateFailure::TransportUnavailable)?;
        let (response, result) = oneshot::channel();
        let stop = self.shutdown.child_token();
        let recover_roots = work_roots.clone();
        let provisional = operation.clone();
        let (adoption, mut adopted) = oneshot::channel();
        let ports = ProvisionalCreate {
            adoption: Some(adoption),
            reservation,
            door: Arc::downgrade(self),
            endpoint,
            operation,
            registered_selection: registration.as_ref().map(|_| requested.clone()),
            selection_write: None,
            input: Some((setup, requested)),
            work_roots,
            bound: Some(self.bind(&owner, stop.clone())),
            prepared: Arc::default(),
            rebase: None,
            settings: None,
            adopted: None,
            response: Some(response),
            stop: stop.clone(),
            configuring: None,
            registration,
            mcp_token_custody,
        };
        let door = ports.door.clone();
        let incarnation = owner.address.incarnation;
        let tasks = self.tasks.clone();
        let intake_ended = self.intake_ended.clone();
        self.tasks.spawn(async move {
            let _session_task = session_task;
            let outcome = run_supervised_attempt(tasks.spawn(launch.task.run_with_intake(
                ports,
                stop,
                intake_ended,
            )))
            .await;
            if let Some(door) = door.upgrade() {
                if let Ok((target, owner, mut guard)) = adopted.try_recv() {
                    let Err(failure) = outcome else { return };
                    let backlog = owner.saves.status();
                    if let Some((task, ports, replacement)) = door.recover_failed_task(
                        &target,
                        &owner,
                        recover_roots.clone(),
                        failure,
                        backlog,
                    ) {
                        guard.disarm();
                        door.run_registered_inner(target, task, ports, replacement, recover_roots);
                    }
                } else {
                    let _retired = door.registry.retire_create(&provisional, incarnation);
                }
            }
        });
        admitted
            .await
            .map_err(|_| OwnerCreateFailure::TransportUnavailable)?
            .map_err(|refusal| {
                let answer = match refusal.rejection {
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
                        effect,
                    )) => effect_in_progress_answer(effect, &refusal.snapshot),
                    other => format!("the session owner refused create: {other:?}"),
                };
                OwnerCreateFailure::Operation(answer)
            })?;
        let (result, selection_write) = result
            .await
            .map_err(|_| OwnerCreateFailure::TransportUnavailable)?;
        if let Some(ticket) = selection_write
            && let Err(error) = ticket.wait().await
        {
            // A confirmed creation still has to be returned to its caller.
            tracing::warn!(%error, "could not confirm the initial model and effort save");
        }
        result
    }
}

impl ProvisionalCreate {
    fn start(
        &mut self,
        address: OwnerAddress,
        operation: Uuid,
        completions: &OwnerCompletionPort,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let door = self.door.upgrade().ok_or(OwnerTaskError::ExecutorStopped)?;
        #[cfg(any(test, feature = "test-support"))]
        door.preparation_fixture
            .panic_at(crate::session_owner_preparation_fixture::ControllerPanic::BeforeCreate);
        let (setup, requested) = self.input.take().ok_or(OwnerTaskError::ExecutorStopped)?;
        let completion = completions.reserve(address)?;
        if let Some(registration) = &self.registration
            && let Err(failure) = registration.validate_launch_link()
        {
            save(
                &self.prepared,
                Some(Err(OwnerCreateFailure::RegistrationBeforeLaunch(failure))),
            );
            return Ok(Some(OwnerEvent::Create(CreateProgress::Failed {
                operation,
                remote: RemoteEffect::None,
            })));
        }
        let bound = self.bound.as_mut().ok_or(OwnerTaskError::ExecutorStopped)?;
        let registration = self
            .registration
            .take()
            .map(|registration| {
                completions
                    .reserve(address)
                    .map(|waiting| (self.endpoint.clone(), registration, waiting))
            })
            .transpose()?;
        let reply = Box::new(CreateOpeningReply {
            reservation: self.reservation.take(),
            operation,
            completion,
            prepared: self.prepared.clone(),
            stop: self.stop.clone(),
            tasks: door.tasks.clone(),
            registration,
            #[cfg(any(test, feature = "test-support"))]
            preparation_fixture: door.preparation_fixture.clone(),
        });
        #[cfg(not(any(test, feature = "test-support")))]
        let _door = door;
        let events = bound
            .observations
            .observed_at(LifecycleObservationScope::Creating, self.stop.clone());
        let request = OpenRequest::Create {
            owner: address,
            attempt: CreateAttempt(operation),
            registration: if reply.registration.is_some() {
                provider_session_machines::harness_lifecycle::CreateRegistration::AwaitCentral
            } else {
                provider_session_machines::harness_lifecycle::CreateRegistration::Standalone
            },
            setup,
            requested,
        };
        if bound
            .binding
            .open(
                request,
                reply,
                events,
                Box::pin(self.stop.clone().cancelled_owned()),
            )
            .is_err()
        {
            return Ok(Some(OwnerEvent::Create(CreateProgress::Failed {
                operation,
                remote: RemoteEffect::None,
            })));
        }
        Ok(None)
    }

    fn adopt(
        &mut self,
        address: OwnerAddress,
        operation: Uuid,
        provider_id: String,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        let door = self.door.upgrade().ok_or(OwnerTaskError::ExecutorStopped)?;
        let id = match SessionId::try_from(provider_id) {
            Ok(id) => id,
            Err(_) => {
                return Ok(Some(OwnerEvent::Create(CreateProgress::Failed {
                    operation,
                    remote: RemoteEffect::Applied,
                })));
            }
        };
        let target = SessionRef {
            endpoint: self.endpoint.clone(),
            session_id: id,
        };
        let Some(Ok(CreatePreparation::Opened)) = take(&self.prepared) else {
            return Err(OwnerTaskError::ExecutorStopped);
        };
        if self.bound.as_ref().is_none_or(|bound| {
            bound
                .binding
                .opening_is_held(OpenAttempt::Create(CreateAttempt(operation)))
                != Held::Held
        }) {
            return Err(OwnerTaskError::ExecutorStopped);
        }
        let mut sessions = door
            .sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (registered, lane) =
            match door
                .registry
                .adopt(&self.operation, address.incarnation, target.clone())
            {
                Ok(adopted) => adopted,
                Err(crate::session_owner_registry::SessionOwnerRegistryError::AlreadyOwned) => {
                    return Ok(Some(OwnerEvent::Create(CreateProgress::AlreadyOwned {
                        operation,
                    })));
                }
                Err(_) => return Err(OwnerTaskError::ExecutorStopped),
            };
        let (owner, mut ports) = door
            .prepare_adopted_with_binding(
                target.clone(),
                registered,
                Some(lane),
                None,
                self.work_roots.clone(),
                self.bound.take().ok_or(OwnerTaskError::ExecutorStopped)?,
            )
            .map_err(|_| OwnerTaskError::ExecutorStopped)?;
        // The supervisor owns caller cleanup even if publication unwinds during adoption.
        let guard = CallsStopGuard::new(&owner.calls);
        self.adoption
            .take()
            .ok_or(OwnerTaskError::ExecutorStopped)?
            .send((target.clone(), owner.clone(), guard))
            .map_err(|_| OwnerTaskError::ExecutorStopped)?;
        if let Some(batch) = self.rebase.take()
            && let Some(result) = ports.execute(
                address,
                OwnerEffect::Publish(batch),
                completions,
                caller_wakes,
            )?
        {
            completions.reserve(address)?.send(result);
        }
        let session = HarnessSessionId(String::from(target.session_id.clone()));
        sessions.insert(target, owner);
        self.adopted = Some(ports);
        drop(sessions);
        self.configure(address, operation, session, completions)?;
        Ok(None)
    }

    fn configure(
        &mut self,
        address: OwnerAddress,
        operation: Uuid,
        session: HarnessSessionId,
        completions: &OwnerCompletionPort,
    ) -> Result<(), OwnerTaskError> {
        let prepared = self.prepared.clone();
        let completion = completions.reserve(address)?.map_if(move |fact| {
            let (report, settings_failure) = match fact {
                CreatedSetupFact::Configured { attempt, report } if attempt.0 == operation => {
                    (report, None)
                }
                CreatedSetupFact::RemainsCreated {
                    attempt,
                    report,
                    failure,
                } if attempt.0 == operation => (report, Some(failure)),
                CreatedSetupFact::ClosedAfterInvalidSetting { attempt, failure }
                    if attempt.0 == operation =>
                {
                    save(
                        &prepared,
                        Some(Err(OwnerCreateFailure::ClosedAfterInvalidSetting(failure))),
                    );
                    return Some(OwnerEvent::Create(CreateProgress::Failed {
                        operation,
                        remote: RemoteEffect::Applied,
                    }));
                }
                _ => return None,
            };
            let facts = Box::new(CreatedSessionFacts {
                capabilities: report.setup.capabilities,
                settings: report.setup.settings,
                observed: report.setup.observed,
                catalogue: Arc::new(ProviderSettingsCatalog::from_record(report.catalogue)),
                router_auto_requested: report.router_auto_requested,
                mode_reason: report.permission_mode.reason,
                keep_fast_off: report.keep_fast_off,
                failed_setting: report.failed_setting,
            });
            save(
                &prepared,
                Some(Ok(CreatePreparation::Configured(Box::new(
                    OwnerCreateReport {
                        session,
                        effective_settings: report.effective_settings,
                        permission_mode: report.permission_mode,
                        settings_failure,
                    },
                )))),
            );
            Some(OwnerEvent::Create(CreateProgress::Configured {
                operation,
                facts,
            }))
        });
        let stop = self.stop.child_token();
        self.configuring = Some(stop.clone());
        self.adopted
            .as_ref()
            .ok_or(OwnerTaskError::ExecutorStopped)?
            .configure_created(
                CreateAttempt(operation),
                completion,
                Box::pin(stop.cancelled_owned()),
            )
            .map_err(|_| OwnerTaskError::ExecutorStopped)
    }

    fn reply(
        &mut self,
        address: OwnerAddress,
        outcome: CreateOutcome,
        caller_wakes: &mut OwnerCallerWakes,
    ) {
        if let Some(configuring) = self.configuring.take() {
            configuring.cancel();
        }
        let result = match outcome {
            CreateOutcome::Adopted(_) => self
                .settings
                .take()
                .ok_or(OwnerCreateFailure::TransportUnavailable),
            CreateOutcome::SessionIdInUse => {
                drop(self.mcp_token_custody.take());
                Err(OwnerCreateFailure::Operation(
                    "this session id is already in use".to_owned(),
                ))
            }
            CreateOutcome::Failed(_) => {
                drop(self.mcp_token_custody.take());
                match take(&self.prepared) {
                    Some(Err(error)) => Err(error),
                    _ => Err(OwnerCreateFailure::TransportUnavailable),
                }
            }
        };
        if let Some(response) = self.response.take() {
            caller_wakes.send(response, (result, self.selection_write.take()));
        }
        if self.adopted.is_none() {
            if let Some(door) = self.door.upgrade() {
                let _retired = door
                    .registry
                    .retire_create(&self.operation, address.incarnation);
            }
            self.stop.cancel();
        }
    }
}

impl SessionOwnerPorts for ProvisionalCreate {
    fn silent_restore_message(
        &self,
        owner: OwnerAddress,
        run: RunAttempt<LoadAttempt>,
    ) -> Option<&'static str> {
        self.adopted.as_ref()?.silent_restore_message(owner, run)
    }

    fn execute_dispatch_mark(
        &mut self,
        address: OwnerAddress,
        mark: provider_session_machines::session_owner::TurnDispatchMark,
        deadline: router_clock::ClockInstant,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        self.adopted
            .as_mut()
            .ok_or(OwnerTaskError::ExecutorStopped)?
            .execute_dispatch_mark(address, mark, deadline, completions, caller_wakes)
    }

    fn execute(
        &mut self,
        address: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        match effect {
            OwnerEffect::Wire(SessionWireRequest::Create { operation }) => {
                self.start(address, operation, completions)
            }
            OwnerEffect::AdoptProviderId {
                operation,
                provider_id,
            } => self.adopt(address, operation, provider_id, completions, caller_wakes),
            OwnerEffect::CreateSettled { outcome, .. } => {
                self.reply(address, outcome, caller_wakes);
                Ok(None)
            }
            OwnerEffect::Publish(batch) if self.adopted.is_none() => {
                self.rebase = Some(batch);
                Ok(None)
            }
            OwnerEffect::ActivateCreated {
                operation,
                generation,
                facts,
            } => {
                let ports = self
                    .adopted
                    .as_mut()
                    .ok_or(OwnerTaskError::ExecutorStopped)?;
                let Some(Ok(CreatePreparation::Configured(settings))) = take(&self.prepared) else {
                    return Err(OwnerTaskError::ExecutorStopped);
                };
                let setup = ActivationSetup::Created {
                    attempt: CreateAttempt(operation),
                    generation,
                };
                let accepted = AcceptedRunSettings {
                    catalogue: facts.catalogue.as_ref().clone().into_record(),
                    router_auto_requested: facts.router_auto_requested,
                };
                // Registration saved the row before configuration. Offer its selection on the
                // same FIFO before activation can let a later user setting overtake it.
                if let Some(request) = self.registered_selection.take() {
                    let (model, effort) = settings
                        .confirmed_selection(request.model.is_some(), request.effort.is_some());
                    if model.is_some() || effort.is_some() {
                        match ports.save_creation_selection(address, model, effort) {
                            Ok(ticket) => self.selection_write = Some(ticket),
                            Err(error) => {
                                tracing::warn!(%error, "could not enqueue the initial model and effort save")
                            }
                        }
                    }
                }
                let progress = match ports.activate(setup, accepted) {
                    Ok(()) => {
                        let retains_live_session = settings
                            .settings_failure
                            .as_ref()
                            .is_none_or(CreatedSettingsFailure::retains_live_session);
                        if let Some(pending) = self.mcp_token_custody.take()
                            && retains_live_session
                        {
                            ports.bind_created_token(pending, generation.number());
                        }
                        self.settings = Some(*settings);
                        CreateProgress::Activated { operation, facts }
                    }
                    Err(reason) => {
                        drop(self.mcp_token_custody.take());
                        save(
                            &self.prepared,
                            Some(Err(OwnerCreateFailure::Activation {
                                reason,
                                session: settings.session,
                                permission_mode: settings.permission_mode,
                            })),
                        );
                        CreateProgress::Failed {
                            operation,
                            remote: RemoteEffect::Applied,
                        }
                    }
                };
                Ok(Some(OwnerEvent::Create(progress)))
            }
            other => self
                .adopted
                .as_mut()
                .ok_or(OwnerTaskError::ExecutorStopped)?
                .execute(address, other, completions, caller_wakes),
        }
    }
}

fn take<T>(value: &Mutex<Option<T>>) -> Option<T> {
    value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

fn save<T>(value: &Mutex<Option<T>>, result: Option<T>) {
    *value
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = result;
}
