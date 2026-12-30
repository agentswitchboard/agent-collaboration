//! Translate the four command calls to the registration, provider and receipt owners.
use super::{HostSessionCommandAdapter, SessionLogKey, provider_session};
use crate::session_authority_adapters::SideRegistration;
use collaboration_protocol::SessionRef;
use switchboard_harness_controller::external_provider_supervisor::harness_connection::ForkReply;
use switchboard_session_command_service::{SideAnswer, SideOperation};
use switchboard_session_payloads::side_fork::{
    SIDE_TTL_SECONDS, SideDisposeReply, SideForkReply, SideKeepReply, SideStatusReply,
};
use switchboard_session_registration::ProviderSessionRegistration;
use switchboard_session_store::side_session_records::{
    ForkFailure, ForkRejection, LeaseLifetime, SideReceipt as Receipt, SideSessionState,
};
use workspace_ids::{PersonId, RequestId, SessionReadAddress};

fn convert<A: serde::Serialize, B: serde::de::DeserializeOwned>(value: A) -> Option<B> {
    serde_json::from_value(serde_json::to_value(value).ok()?).ok()
}

fn status(receipt: Receipt, state: Option<SideSessionState>) -> Option<SideStatusReply> {
    use SideStatusReply as Reply;
    use switchboard_session_payloads::side_fork::SideSessionState as Wire;
    Some(match receipt {
        Receipt::Opened {
            parent,
            child,
            lease,
            workspace,
        } => Reply::ForkOpened {
            child,
            parent,
            lease_id: lease,
            workspace_id: workspace,
            expires_in_seconds: SIDE_TTL_SECONDS,
            state: match state? {
                SideSessionState::Active => Wire::Active,
                SideSessionState::Keeping => Wire::Keeping,
                SideSessionState::Kept => Wire::Kept,
                SideSessionState::Disposed => Wire::Disposed,
            },
        },
        Receipt::KeepPending { child } => Reply::KeepPending { child },
        Receipt::Kept { session } => Reply::Kept { session },
        Receipt::Disposed => Reply::Disposed {},
        Receipt::ForkFailed(reason) => Reply::ForkFailed {
            reason: convert(reason)?,
        },
        Receipt::ForkRefused(reason) => Reply::Refused {
            reason: convert(reason)?,
        },
        Receipt::KeepRefused(reason) => Reply::Refused {
            reason: convert(reason)?,
        },
        Receipt::DisposeRefused(reason) => Reply::Refused {
            reason: convert(reason)?,
        },
    })
}

impl HostSessionCommandAdapter {
    pub(super) async fn side_call(
        &self,
        log: &SessionLogKey,
        owner: &PersonId,
        operation: SideOperation,
    ) -> Option<SideAnswer> {
        let target = provider_session(log)?;
        let slot = self.supervisor.registration_slot();
        let registrar = slot.get()?;
        match operation {
            SideOperation::Fork(q) => {
                let receipt = if let Some((receipt, _)) = registrar
                    .side_result(&q.address, owner, &q.request_id)
                    .await
                    .ok()?
                {
                    receipt
                } else {
                    let attempt = self
                        .open_side(registrar, &target, &q.address, owner, &q.request_id)
                        .await;
                    match attempt {
                        Ok(()) => {
                            registrar
                                .side_result(&q.address, owner, &q.request_id)
                                .await
                                .ok()??
                                .0
                        }
                        Err(answer) => registrar
                            .side_rejection(owner, &q.request_id, *answer)
                            .await
                            .ok()?,
                    }
                };
                Some(SideAnswer::Fork(match receipt {
                    Receipt::Opened {
                        child,
                        parent,
                        lease,
                        workspace,
                    } if parent == q.address => SideForkReply::Opened {
                        child,
                        parent,
                        lease_id: lease,
                        workspace_id: workspace,
                        expires_in_seconds: SIDE_TTL_SECONDS,
                    },
                    Receipt::ForkRefused(reason) => SideForkReply::Refused {
                        reason: convert(reason)?,
                    },
                    Receipt::ForkFailed(reason) => SideForkReply::Failed {
                        reason: convert(reason)?,
                    },
                    _ => return None,
                }))
            }
            SideOperation::Keep(q) => {
                let receipt = registrar
                    .change_side_session(&target, &q.child, owner, &q.lease_id, &q.request_id, true)
                    .await
                    .ok()?;
                Some(SideAnswer::Keep(match receipt {
                    Receipt::Kept { session } => SideKeepReply::Kept { session },
                    Receipt::KeepPending { .. } => SideKeepReply::OutcomeUnknown {},
                    Receipt::KeepRefused(reason) => SideKeepReply::Refused {
                        reason: convert(reason)?,
                    },
                    _ => return None,
                }))
            }
            SideOperation::Dispose(q) => {
                let receipt = registrar
                    .change_side_session(
                        &target,
                        &q.child,
                        owner,
                        &q.lease_id,
                        &q.request_id,
                        false,
                    )
                    .await
                    .ok()?;
                Some(SideAnswer::Dispose(match receipt {
                    Receipt::Disposed => {
                        self.supervisor.retirement_callback()(target).await;
                        SideDisposeReply::Disposed {}
                    }
                    Receipt::DisposeRefused(reason) => SideDisposeReply::Refused {
                        reason: convert(reason)?,
                    },
                    _ => return None,
                }))
            }
            SideOperation::Status(q) => Some(SideAnswer::Status(
                match registrar
                    .side_result(&q.address, owner, &q.request_id)
                    .await
                    .ok()?
                {
                    Some((receipt, state)) => status(receipt, state)?,
                    None => SideStatusReply::Unknown {},
                },
            )),
        }
    }

    async fn open_side(
        &self,
        registrar: &ProviderSessionRegistration,
        target: &SessionRef,
        parent: &SessionReadAddress,
        owner: &PersonId,
        request: &RequestId,
    ) -> Result<(), Box<Receipt>> {
        let failed = || Receipt::ForkFailed(ForkFailure::ProviderFailed);
        let record = {
            let mut store = self.restore_store.lock().await;
            if store
                .side_session(target)
                .await
                .map_err(|_| failed())?
                .is_some_and(|s| !matches!(s.lifetime, LeaseLifetime::Kept))
            {
                return Err(Box::new(Receipt::ForkRefused(
                    ForkRejection::ParentIsEphemeral,
                )));
            }
            store
                .session_record(target)
                .await
                .map_err(|_| failed())?
                .ok_or(Receipt::ForkRefused(ForkRejection::ChatNotLoaded))?
        };
        if record.desired_state != switchboard_session_store_contracts::SessionDesiredState::Open {
            return Err(Box::new(Receipt::ForkRefused(ForkRejection::ParentNotOpen)));
        }
        let record = self
            .supervisor
            .bounded_fork_record(record)
            .ok_or(Receipt::ForkRefused(ForkRejection::NotOfferedByAgent))?;
        let registration = registrar
            .prepare_owner_fork(&record)
            .await
            .map_err(|_| Receipt::ForkRefused(ForkRejection::NotPermitted))?;
        let opening = SideRegistration {
            registration,
            parent: parent.clone(),
            owner: owner.clone(),
            request: request.clone(),
        };
        match self
            .supervisor
            .fork_provider_session(record, None, Box::new(opening))
            .await
        {
            ForkReply::Created(_) => Ok(()),
            ForkReply::Unsupported => Err(Box::new(Receipt::ForkRefused(
                ForkRejection::NotOfferedByAgent,
            ))),
            ForkReply::Lost => Err(Box::new(Receipt::ForkFailed(ForkFailure::EndedUnknown))),
            ForkReply::NotAsked => Err(Box::new(Receipt::ForkRefused(ForkRejection::Busy))),
            ForkReply::Refused | ForkReply::NotKept => Err(Box::new(failed())),
        }
    }
}
