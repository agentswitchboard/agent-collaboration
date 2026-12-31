#![deny(clippy::wildcard_enum_match_arm)]
//! Central's S4a wake service: every wake operation and the first-fire observation, applied
//! inside the organization's lent transaction on either host. The caller arrives already
//! proven by the boundary that received the request; ids and time come from the injected
//! context. Every write is recorded under its operation id, refusals included, so a repeat
//! is answered once.
use crate::s4a_delivery_store_rows::DeliveryRecord;
use crate::s4a_operation_receipt::{
    OperationIdentity, ReceiptDecision, RecordedReceipt, caller_scope, decide_receipt, replay_fits,
};
use crate::s4a_wake_errors::Refusal;
use crate::s4a_wake_model::{TrackedWake, WakeCaller, WakeCreator, WakeRefusal};
use crate::s4a_wake_repository::{
    StoredReceipt, WakeListQuery, WakeRepository, WakeVisibility, stored_state,
};
use crate::s4a_wake_store_rows::{WakeRecord, creator_key};
use crate::s4a_wake_views::{delivery, summary};
use central_engine_model::Context;
use central_storage::StoreFailure;
use fleet_identity_protocol::SessionRecipientStanding;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::{future::Future, pin::Pin};
use workspace_ids::{CentralSessionId, SessionRef, WakeId};
use workspace_model::automation_timing::{DeliveryId, WakeState};
use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, MAX_WAKE_LIST_PAGE_BYTES, OperationId, WakeAnswer, WakeCommandReply,
    WakeFieldName, WakeOperation, WakeOperationStatus, WakePageLimit, WakeResult, WakeStateFilter,
    WakeSummaryView,
};

#[path = "s4a_wake_service_lifecycle.rs"]
mod lifecycle;

#[path = "s4a_wake_service_delivery.rs"]
mod delivery_writes;

#[path = "s4a_wake_service_engine.rs"]
mod engine;

#[path = "s4a_wake_service_engine_due.rs"]
mod engine_due;

#[path = "s4a_wake_service_handoff.rs"]
mod handoff;

#[path = "s4a_wake_service_settlement.rs"]
mod settlement;

pub use engine::S4aDueResult;
pub use handoff::{DeliveryPorts, ExpireWakeOffer, MachineConnected, PlanWakeOffer};
pub use settlement::{WakeMailOutcome, WakeMailSettlement};

/// Where a wake's first-fire wait stands now. A wait on a wake that is still active and has
/// not fired holds until the boundary's injected deadline; the service never waits itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FirstFireObservation {
    Settled(FirstFireAnswer),
    StillWaiting,
}

pub struct S4aWakeService<'a, Transaction> {
    changes: Vec<fleet_contracts::WakeChange>,
    pub(crate) repository: WakeRepository<'a, Transaction>,
}

pub type WakeRecipientLookup<Transaction> = for<'lookup> fn(
    &'lookup mut Transaction,
    &'lookup SessionRef,
) -> Pin<
    Box<dyn Future<Output = Result<SessionRecipientStanding, StoreFailure>> + Send + 'lookup>,
>;

/// A write's own outcome: its recorded result, or a Central fault that records nothing.
pub(crate) type WriteResult = Result<WakeResult, StoreFailure>;

impl<Transaction: CentralTransaction> S4aWakeService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    /// The transaction owner publishes these only on a successful commit.
    pub fn into_changes(self) -> Vec<fleet_contracts::WakeChange> {
        self.changes
    }

    pub fn in_transaction(transaction: &mut Transaction) -> S4aWakeService<'_, Transaction> {
        S4aWakeService {
            changes: Vec::new(),
            repository: WakeRepository { tx: transaction },
        }
    }

    #[cfg(test)]
    pub(crate) async fn execute_fixture(
        &mut self,
        caller: &WakeCaller,
        operation: WakeOperation,
        context: &mut Context<'_>,
    ) -> Result<WakeCommandReply, StoreFailure>
    where
        Transaction: Send,
    {
        self.execute(caller, operation, context, |transaction, target| {
            Box::pin(async move {
                match (WakeRepository { tx: transaction })
                    .live_session(target)
                    .await?
                {
                    Some(session_id) => Ok(SessionRecipientStanding::Live { session_id }),
                    None => Ok(SessionRecipientStanding::Missing),
                }
            })
        })
        .await
    }

    /// Answers one wake operation from a proven caller. A `StoreFailure` means nothing may be
    /// committed: the boundary rolls the transaction back and answers it as unavailable.
    pub async fn execute(
        &mut self,
        caller: &WakeCaller,
        operation: WakeOperation,
        context: &mut Context<'_>,
        recipient_standing: WakeRecipientLookup<Transaction>,
    ) -> Result<WakeCommandReply, StoreFailure> {
        let subject = operation.subject();
        let result = match OperationIdentity::of(caller, &operation)? {
            None => self.read(caller, &operation).await?,
            Some(identity) => {
                let stored = self.repository.receipt(&identity.operation_id).await?;
                let decision = match stored {
                    Some(receipt) if receipt.operation_kind.starts_with("s4b_schedule_") => {
                        ReceiptDecision::Conflict
                    }
                    other => {
                        let recorded = other.map(StoredReceipt::decode).transpose()?;
                        decide_receipt(&identity, recorded.as_ref())
                    }
                };
                match decision {
                    // The receipt matched by identity; its answer must still answer this
                    // very request (its wake, its delivery), or the record is damaged.
                    ReceiptDecision::Replay(result) => {
                        if !replay_fits(&result, &subject) {
                            return Err(corrupt("automation_operation_receipts.reply_json"));
                        }
                        result
                    }
                    ReceiptDecision::Conflict => {
                        WakeResult::Failed(Refusal::operation_id_reused().about(&operation)?)
                    }
                    ReceiptDecision::Apply => {
                        let live_recipient = if let WakeOperation::Send { target, .. } = &operation
                        {
                            use workspace_model::s4a_wake_wire::{WakeErrorCode, WakeNextAction};
                            let refusal = match recipient_standing(self.repository.tx, target)
                                .await?
                            {
                                SessionRecipientStanding::Missing => Err(Refusal::invalid(
                                    WakeErrorCode::RecipientSessionMissing,
                                    WakeFieldName::Target,
                                    WakeNextAction::FixRequest,
                                )),
                                SessionRecipientStanding::Closed { .. } => Err(Refusal::invalid(
                                    WakeErrorCode::RecipientSessionClosed,
                                    WakeFieldName::Target,
                                    WakeNextAction::FixRequest,
                                )),
                                SessionRecipientStanding::Ended => Err(Refusal::invalid(
                                    WakeErrorCode::RecipientSessionEnded,
                                    WakeFieldName::Target,
                                    WakeNextAction::FixRequest,
                                )),
                                SessionRecipientStanding::WorkspaceNotAllowed
                                | SessionRecipientStanding::Detached { .. } => {
                                    Err(Refusal::not_authorized(WakeFieldName::Target))
                                }
                                SessionRecipientStanding::Live { session_id } => Ok(session_id),
                            };
                            match refusal {
                                Ok(session_id) => Some(session_id),
                                Err(refusal) => {
                                    return Ok(WakeCommandReply {
                                        subject,
                                        result: WakeResult::Failed(refusal.about(&operation)?),
                                    });
                                }
                            }
                        } else {
                            None
                        };
                        let result = self
                            .write(caller, &operation, context, live_recipient.as_ref())
                            .await?;
                        let receipt = RecordedReceipt {
                            identity,
                            result: result.clone(),
                            recorded_at: context.now,
                        };
                        self.repository.insert_receipt(&receipt.stored()?).await?;
                        result
                    }
                }
            }
        };
        Ok(WakeCommandReply { subject, result })
    }

    async fn write(
        &mut self,
        caller: &WakeCaller,
        operation: &WakeOperation,
        context: &mut Context<'_>,
        live_recipient: Option<&CentralSessionId>,
    ) -> WriteResult {
        match operation {
            WakeOperation::Send { .. } => {
                let recipient =
                    live_recipient.ok_or_else(|| corrupt("wake send has no admitted recipient"))?;
                self.send(caller, operation, context, recipient).await
            }
            WakeOperation::Cancel { .. }
            | WakeOperation::Pause { .. }
            | WakeOperation::Resume { .. } => self.lifecycle(caller, operation, context).await,
            WakeOperation::DeliveryReconcile { .. }
            | WakeOperation::DeliveryDiscard { .. }
            | WakeOperation::RetryDelivery { .. }
            | WakeOperation::DiscardDelivery { .. } => {
                self.delivery_write(caller, operation, context).await
            }
            WakeOperation::List { .. }
            | WakeOperation::Show { .. }
            | WakeOperation::DeliveryList { .. }
            | WakeOperation::DeliveryShow { .. }
            | WakeOperation::OperationShow { .. } => self.read(caller, operation).await,
        }
    }

    async fn read(&mut self, caller: &WakeCaller, operation: &WakeOperation) -> WriteResult {
        let failed =
            |refusal: Refusal| -> WriteResult { Ok(WakeResult::Failed(refusal.about(operation)?)) };
        let answer = match operation {
            WakeOperation::List {
                state,
                target,
                limit,
                after_wake_id,
            } => {
                self.list(
                    caller,
                    *state,
                    target.as_ref(),
                    *limit,
                    after_wake_id.as_ref(),
                )
                .await?
            }
            WakeOperation::Show { wake_id } => match self.visible_wake(caller, wake_id).await? {
                Ok(record) => WakeAnswer::Shown {
                    wake: Box::new(summary(&record)),
                    text: record.wake.definition.message.text.clone(),
                },
                Err(refusal) => return failed(refusal),
            },
            WakeOperation::DeliveryList {
                wake_id,
                limit,
                after_delivery_id,
            } => match self.visible_wake(caller, wake_id).await? {
                Ok(record) => {
                    self.delivery_page(&record.wake, *limit, after_delivery_id.as_ref())
                        .await?
                }
                Err(refusal) => return failed(refusal),
            },
            WakeOperation::DeliveryShow { delivery_id } => {
                match self.visible_delivery(caller, delivery_id).await? {
                    Ok((_, record)) => WakeAnswer::DeliveryShown {
                        delivery: delivery(&record),
                    },
                    Err(refusal) => return failed(refusal),
                }
            }
            WakeOperation::OperationShow { operation_id } => WakeAnswer::OperationShown {
                operation_id: operation_id.clone(),
                status: self.operation_status(caller, operation_id).await?,
            },
            WakeOperation::Send { .. }
            | WakeOperation::Cancel { .. }
            | WakeOperation::Pause { .. }
            | WakeOperation::Resume { .. }
            | WakeOperation::DeliveryReconcile { .. }
            | WakeOperation::RetryDelivery { .. }
            | WakeOperation::DiscardDelivery { .. }
            | WakeOperation::DeliveryDiscard { .. } => {
                return Err(corrupt("s4a wake write routed as a read"));
            }
        };
        Ok(WakeResult::Answered(answer))
    }

    async fn list(
        &mut self,
        caller: &WakeCaller,
        state: Option<WakeStateFilter>,
        target: Option<&workspace_ids::SessionRef>,
        limit: WakePageLimit,
        after: Option<&WakeId>,
    ) -> Result<WakeAnswer, StoreFailure> {
        let visibility = match caller {
            WakeCaller::Owner { .. } => None,
            WakeCaller::Session { session } => {
                let central_session_id = self.repository.live_session(session).await?;
                Some(WakeVisibility {
                    creator_key: creator_key(&WakeCreator::Session {
                        session: session.clone(),
                    }),
                    target: session.clone(),
                    central_session_id,
                })
            }
        };
        let target_central_session_id = match target {
            Some(target) => self.repository.live_session(target).await?,
            None => None,
        };
        let page = usize::from(limit.get());
        let mut wakes = self
            .repository
            .list(WakeListQuery {
                after: after.cloned(),
                state: state.map(filter_state),
                target: target.cloned(),
                target_central_session_id,
                visibility,
                fetch: i64::from(limit.get()) + 1,
            })
            .await?;
        let fetched = wakes.len();
        wakes.truncate(page);
        let listed = within_page_bytes(wakes.iter().map(summary))?;
        // Rows were left out, by the limit or by the page's bytes: continue after the last
        // listed one, which strictly precedes every row left out.
        let next_after_wake_id = (listed.len() < fetched)
            .then(|| listed.last().map(|listed| listed.wake_id.clone()))
            .flatten();
        Ok(WakeAnswer::Listed {
            limit,
            after_wake_id: after.cloned(),
            wakes: listed,
            next_after_wake_id,
        })
    }

    async fn delivery_page(
        &mut self,
        wake: &TrackedWake,
        limit: WakePageLimit,
        after: Option<&DeliveryId>,
    ) -> Result<WakeAnswer, StoreFailure> {
        let page = usize::from(limit.get());
        let definition = &wake.definition;
        let mut deliveries = self
            .repository
            .deliveries(
                &definition.wake_id,
                &definition.creator,
                after,
                i64::from(limit.get()) + 1,
            )
            .await?;
        let more = deliveries.len() > page;
        deliveries.truncate(page);
        let next_after_delivery_id = more
            .then(|| {
                deliveries
                    .last()
                    .map(|record| record.delivery.delivery_id.clone())
            })
            .flatten();
        Ok(WakeAnswer::DeliveriesListed {
            wake_id: definition.wake_id.clone(),
            limit,
            after_delivery_id: after.cloned(),
            deliveries: deliveries.iter().map(delivery).collect(),
            next_after_delivery_id,
        })
    }

    /// What Central recorded for `operation_id`, to a caller who sent it (or the owner).
    async fn operation_status(
        &mut self,
        caller: &WakeCaller,
        operation_id: &OperationId,
    ) -> Result<WakeOperationStatus, StoreFailure> {
        let Some(recorded) = self
            .repository
            .receipt(operation_id)
            .await?
            .filter(|receipt| !receipt.operation_kind.starts_with("s4b_schedule_"))
            .map(StoredReceipt::decode)
            .transpose()?
        else {
            return Ok(WakeOperationStatus::NotFound {});
        };
        if !caller.is_owner() && recorded.identity.caller_scope != caller_scope(caller)? {
            return Ok(WakeOperationStatus::NotFound {});
        }
        Ok(match recorded.result {
            WakeResult::Answered(answer) => WakeOperationStatus::Applied {
                answer: Box::new(answer),
            },
            WakeResult::Failed(error) => WakeOperationStatus::Failed {
                error: Box::new(error),
            },
        })
    }

    /// Where the first-fire wait on `wake_id` stands now, for a caller allowed to see it.
    pub async fn observe_first_fire(
        &mut self,
        caller: &WakeCaller,
        wake_id: &WakeId,
    ) -> Result<Result<FirstFireObservation, WakeRefusalKind>, StoreFailure> {
        let record = match self.visible_wake(caller, wake_id).await? {
            Ok(record) => record,
            Err(refusal) => return Ok(Err(WakeRefusalKind::from_refusal(&refusal))),
        };
        let wake = &record.wake;
        Ok(Ok(match (&wake.first_fire, wake.state) {
            (Some(fire), _) => FirstFireObservation::Settled(FirstFireAnswer::Fired {
                occurrence_id: fire.occurrence_id.clone(),
                due_at: fire.due_at,
                fired_at: fire.fired_at,
            }),
            (None, WakeState::Active) => FirstFireObservation::StillWaiting,
            (None, WakeState::Paused) => FirstFireObservation::Settled(FirstFireAnswer::Paused {}),
            (None, WakeState::Cancelled) => {
                FirstFireObservation::Settled(FirstFireAnswer::Cancelled {})
            }
            (None, WakeState::Finished { reason }) => {
                FirstFireObservation::Settled(FirstFireAnswer::FinishedWithoutFiring { reason })
            }
        }))
    }

    async fn caller_may_manage_record(
        &mut self,
        caller: &WakeCaller,
        record: &WakeRecord,
    ) -> Result<bool, StoreFailure> {
        let definition = &record.wake.definition;
        if caller.may_manage(&definition.creator, &definition.message.target) {
            return Ok(true);
        }
        let WakeCaller::Session { session } = caller else {
            return Ok(false);
        };
        let Some(target_central) = &record.target_central_session_id else {
            return Ok(false);
        };
        Ok(self.repository.live_session(session).await?.as_ref() == Some(target_central))
    }

    /// The wake, when the caller is its creator, its target session or the owner.
    pub(crate) async fn visible_wake(
        &mut self,
        caller: &WakeCaller,
        wake_id: &WakeId,
    ) -> Result<Result<WakeRecord, Refusal>, StoreFailure> {
        let Some(record) = self.repository.wake(wake_id).await? else {
            return Ok(Err(Refusal::wake_not_found()));
        };
        if !self.caller_may_manage_record(caller, &record).await? {
            return Ok(Err(Refusal::not_authorized(WakeFieldName::WakeId)));
        }
        Ok(Ok(record))
    }

    /// The delivery and its wake, when the caller may see the wake.
    pub(crate) async fn visible_delivery(
        &mut self,
        caller: &WakeCaller,
        delivery_id: &DeliveryId,
    ) -> Result<Result<(WakeRecord, DeliveryRecord), Refusal>, StoreFailure> {
        let Some(stored) = self.repository.delivery(delivery_id).await? else {
            return Ok(Err(Refusal::delivery_not_found()));
        };
        let wake_id: WakeId = stored
            .wake_id
            .parse()
            .map_err(|_| corrupt("automation_wake_deliveries.wake_id"))?;
        let Some(wake) = self.repository.wake(&wake_id).await? else {
            return Err(corrupt("automation_wake_deliveries.wake_id"));
        };
        if !self.caller_may_manage_record(caller, &wake).await? {
            return Ok(Err(Refusal::not_authorized(WakeFieldName::DeliveryId)));
        }
        let record = stored.decode(&wake.wake.definition.creator)?;
        Ok(Ok((wake, record)))
    }
}

/// Why a first-fire wait is refused before it can observe anything.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WakeRefusalKind {
    WakeNotFound,
    NotAuthorized,
}

impl WakeRefusalKind {
    fn from_refusal(refusal: &Refusal) -> Self {
        if refusal.code == workspace_model::s4a_wake_wire::WakeErrorCode::WakeNotFound {
            Self::WakeNotFound
        } else {
            Self::NotAuthorized
        }
    }
}

/// The leading wakes whose encoded JSON, with a separator after each, fits
/// [`MAX_WAKE_LIST_PAGE_BYTES`]; the first always does, since one wake encodes far below it.
fn within_page_bytes(
    summaries: impl Iterator<Item = WakeSummaryView>,
) -> Result<Vec<WakeSummaryView>, StoreFailure> {
    let mut listed = Vec::new();
    let mut bytes = 0_usize;
    for summary in summaries {
        let encoded = serde_json::to_vec(&summary)
            .map_err(|_| corrupt("automation_wakes.summary"))?
            .len()
            + 1;
        if !listed.is_empty() && bytes + encoded > MAX_WAKE_LIST_PAGE_BYTES {
            break;
        }
        bytes += encoded;
        listed.push(summary);
    }
    Ok(listed)
}

fn filter_state(filter: WakeStateFilter) -> &'static str {
    match filter {
        WakeStateFilter::Active => stored_state(WakeState::Active),
        WakeStateFilter::Paused => stored_state(WakeState::Paused),
        WakeStateFilter::Cancelled => stored_state(WakeState::Cancelled),
        WakeStateFilter::Finished => "finished",
    }
}

/// A domain refusal that is a Central fault, never a caller's: recorded as nothing.
pub(crate) fn central_fault(refusal: &WakeRefusal) -> Option<StoreFailure> {
    match refusal {
        WakeRefusal::InvalidIdentifier => Some(corrupt("injected wake identifier")),
        WakeRefusal::TimingViolation { .. }
        | WakeRefusal::TimeOutOfRange { .. }
        | WakeRefusal::InvalidInput { .. }
        | WakeRefusal::ExpiryRequired
        | WakeRefusal::LifetimeTooLong { .. }
        | WakeRefusal::WakeExists { .. }
        | WakeRefusal::NotAuthorized
        | WakeRefusal::InvalidState { .. }
        | WakeRefusal::NoOccurrence
        | WakeRefusal::StaleAttempt
        | WakeRefusal::DeliverySuperseded
        | WakeRefusal::DeliveryAlreadyOpen
        | WakeRefusal::WakeExpired => None,
    }
}

#[cfg(test)]
#[path = "s4a_wake_service_test.rs"]
mod tests;
