//! Opening reply bridge for provisional creates (extracted from `session_owner_door_creation.rs`).

use std::sync::{Arc, Mutex};

use acp_client_runtime::session_owner_task::OwnerCompletion;
use collaboration_protocol::{EndpointRef, SessionId, SessionRef};
use provider_session_machines::{
    harness_lifecycle::{CreationEffect, OpeningFact, ReservedReply},
    session_owner::{CreateProgress, OwnerEvent, RemoteEffect},
};
use switchboard_session_registration::{ProviderLaunchRegistration, RegistrationFailure};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{CreatePreparation, OwnerCreateFailure, PreparedCreate, save};

pub(super) struct CreateOpeningReply {
    pub(super) reservation:
        Option<std::sync::Weak<codex_router_antigravity_pool::AccountReservationGuard>>,
    pub(super) operation: Uuid,
    pub(super) completion: OwnerCompletion,
    pub(super) prepared: Arc<Mutex<Option<PreparedCreate>>>,
    pub(super) stop: CancellationToken,
    pub(super) tasks: tokio_util::task::TaskTracker,
    pub(super) registration: Option<(EndpointRef, ProviderLaunchRegistration, OwnerCompletion)>,
    #[cfg(test)]
    pub(super) preparation_fixture:
        Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
}

impl ReservedReply<OpeningFact> for CreateOpeningReply {
    fn send(mut self: Box<Self>, reply: OpeningFact) {
        let operation = self.operation;
        let (prepared, progress) = match reply {
            OpeningFact::Created { attempt, session } if attempt.0 == operation => (
                Ok(CreatePreparation::Opened),
                CreateProgress::ProviderId {
                    operation,
                    provider_id: session.0,
                },
            ),
            OpeningFact::CreateFailed {
                attempt,
                remote,
                failure,
            } if attempt.0 == operation => (
                Err(OwnerCreateFailure::Opening(failure)),
                CreateProgress::Failed {
                    operation,
                    remote: match remote {
                        CreationEffect::None => RemoteEffect::None,
                        CreationEffect::Applied => RemoteEffect::Applied,
                        CreationEffect::Unknown => RemoteEffect::Unknown,
                    },
                },
            ),
            _ => return,
        };
        if let (Some(reservation), CreateProgress::ProviderId { provider_id, .. }) =
            (&self.reservation, &progress)
            && reservation
                .upgrade()
                .is_none_or(|held| held.record_pin(provider_id.clone()).is_err())
        {
            save(
                &self.prepared,
                Some(Err(OwnerCreateFailure::Operation(
                    "Antigravity account pin collision".into(),
                ))),
            );
            self.completion
                .send(OwnerEvent::Create(CreateProgress::Failed {
                    operation,
                    remote: RemoteEffect::Applied,
                }));
            return;
        }
        if let Some((endpoint, registration, waiting)) = self.registration.take()
            && let CreateProgress::ProviderId { provider_id, .. } = &progress
        {
            let Ok(session_id) = SessionId::try_from(provider_id.clone()) else {
                save(
                    &self.prepared,
                    Some(Err(OwnerCreateFailure::Registration(
                        RegistrationFailure::UnsupportedProgram,
                    ))),
                );
                self.completion
                    .send(OwnerEvent::Create(CreateProgress::Failed {
                        operation,
                        remote: RemoteEffect::Applied,
                    }));
                return;
            };
            waiting.send(OwnerEvent::Create(CreateProgress::AwaitingRegistration {
                operation,
            }));
            let Self {
                stop,
                tasks,
                completion,
                prepared: slot,
                ..
            } = *self;
            tasks.spawn(async move {
                if stop.is_cancelled() {
                    return;
                }
                let result = registration
                    .register_opening(
                        SessionRef {
                            endpoint,
                            session_id,
                        },
                        &stop,
                    )
                    .await;
                let (prepared, progress) = match result {
                    Ok(()) => (prepared, progress),
                    Err(failure) => (
                        Err(OwnerCreateFailure::Registration(failure)),
                        CreateProgress::Failed {
                            operation,
                            remote: RemoteEffect::Applied,
                        },
                    ),
                };
                save(&slot, Some(prepared));
                completion.send(OwnerEvent::Create(progress));
            });
            return;
        }
        #[cfg(test)]
        if prepared.is_ok()
            && let Some(release) = self.preparation_fixture.hold_create()
        {
            let Self {
                stop,
                tasks,
                completion,
                prepared: slot,
                ..
            } = *self;
            tasks.spawn(async move {
                tokio::select! {
                    _released = release => {}
                    () = stop.cancelled() => return,
                }
                save(&slot, Some(prepared));
                completion.send(OwnerEvent::Create(progress));
            });
            return;
        }
        save(&self.prepared, Some(prepared));
        self.completion.send(OwnerEvent::Create(progress));
    }
}
