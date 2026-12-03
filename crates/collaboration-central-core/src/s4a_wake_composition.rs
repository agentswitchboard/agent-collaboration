//! Core composes S4a wakes with mail: only Core may use both owners. The host lends one
//! organization transaction per unit of work and commits or rolls it back; every write here
//! happens inside that loan.
//!
//! - A due S4a wake fires, or a delivery's single retry is handed off again, under its own
//!   `s4a_wake` or `s4a_wake_delivery` attempt record: a damaged row is charged to that one
//!   subject and never stops the others.
//! - A receipt that settles a wake mail message advances the delivery that handed it off in
//!   the receipt's own transaction.
//! - An offer Central expires advances its delivery right after the expiry commits.
use central_engine_model::{
    Context, EngineTime, FailureRecord, InstanceKey, ItemFailureClass, MachineKind,
};
use central_storage::{CorruptReason, EngineAlarmPlan, StoreFailure};
use fleet_contracts::EngineSubject;
use fleet_engine::{
    CheckedAttempt, CheckedDueFailure, CheckedDueUnit, observe_checked_attempt,
    record_checked_attempt,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_mail::direct_store_writes::{DirectApplyFailure, DirectWriteOutcome};
use fleet_mail::{ApplyReceipt, RestoredMailReceipt, SettledWakeOutcome};
use fleet_runtime_ports::{Clock, IdSource};
use fleet_wakes::{S4aDueResult, S4aWakeService, WakeMailOutcome, WakeMailSettlement};
use futures_util::future::BoxFuture;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;
use workspace_ids::{MessageId, WakeId};
use workspace_model::automation_timing::DeliveryId;

/// The host's loan of one organization transaction to Core's S4a work.
pub trait S4aWakeTransactions: Send + Sync {
    /// Applies one due S4a row and commits it, or rolls it back and returns the rejection.
    fn apply_due(
        &self,
        work: S4aDueWork,
    ) -> BoxFuture<'_, Result<CheckedDueUnit<Box<RejectedS4aDue>>, CheckedDueFailure>>;

    /// Charges a rejection the host rolled back to its own subject, in a fresh transaction.
    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4aDue>,
        now: EngineTime,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>>;

    /// Advances the delivery of an offer Central just expired, and commits.
    fn settle_expired_mail(&self, work: ExpiredWakeMail)
    -> BoxFuture<'_, Result<(), StoreFailure>>;

    /// Runs one S4a wake operation from an already proven caller, and commits. A host built
    /// without its own fixtures answers unavailable.
    #[cfg(feature = "test-support")]
    fn execute_command(
        &self,
        command: S4aWakeCommand,
    ) -> BoxFuture<'_, Result<workspace_model::s4a_wake_wire::WakeCommandReply, StoreFailure>> {
        drop(command);
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }
}

/// The engine's id source as the machines draw from it.
struct EngineIds<'source>(&'source dyn IdSource);

impl central_engine_model::IdSource for EngineIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

/// Which S4a due row is applied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum S4aDueKind {
    Wake,
    Delivery,
}

impl S4aDueKind {
    pub(crate) fn machine_kind(self) -> MachineKind {
        match self {
            Self::Wake => MachineKind("s4a_wake"),
            Self::Delivery => MachineKind("s4a_wake_delivery"),
        }
    }
}

/// One due S4a row and the Central time and ids it is applied with.
pub struct S4aDueWork {
    pub(crate) kind: S4aDueKind,
    pub(crate) key: InstanceKey,
    pub(crate) occurrence: EngineTime,
    pub(crate) now: EngineTime,
    pub(crate) ids: Arc<dyn IdSource>,
}

/// A due unit rolled back over a damaged row, charged afterwards to its own subject.
pub struct RejectedS4aDue {
    work: S4aDueWork,
    attempt: Option<FailureRecord>,
    class: ItemFailureClass,
}

/// The owning host must roll back before returning this result to the Engine.
pub enum S4aDueRollback {
    Rejected(Box<RejectedS4aDue>),
    Failed(CheckedDueFailure),
}

impl S4aDueRollback {
    pub fn after_rollback(self) -> Result<CheckedDueUnit<Box<RejectedS4aDue>>, CheckedDueFailure> {
        match self {
            Self::Rejected(rejected) => Ok(CheckedDueUnit::Rejected(rejected)),
            Self::Failed(failure) => Err(failure),
        }
    }
}

fn corrupt_class(reason: CorruptReason) -> ItemFailureClass {
    let column = match reason {
        CorruptReason::BadValue { column }
        | CorruptReason::UnknownKind { column }
        | CorruptReason::MissingColumn { column } => column,
    };
    ItemFailureClass::CorruptRow {
        column,
        raw_value: None,
    }
}

impl S4aDueWork {
    fn subject(&self) -> EngineSubject {
        EngineSubject {
            kind: self.kind.machine_kind(),
            key: self.key.clone(),
        }
    }

    /// Applies the row under its own attempt record on the lent transaction.
    pub async fn apply<T: CentralTransaction>(
        self,
        transaction: &mut T,
    ) -> Result<CheckedDueUnit<Box<RejectedS4aDue>>, S4aDueRollback>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let failed =
            |failure: StoreFailure| S4aDueRollback::Failed(CheckedDueFailure::from_store(failure));
        let subject = self.subject();
        let previous = match observe_checked_attempt(transaction, &subject, self.now)
            .await
            .map_err(failed)?
        {
            CheckedAttempt::Deferred => return Ok(CheckedDueUnit::Stale),
            CheckedAttempt::Ready(previous) => previous,
            CheckedAttempt::Corrupt(class) => {
                return record_checked_attempt(
                    transaction,
                    &subject,
                    None,
                    class,
                    self.now,
                    self.ids.as_ref(),
                )
                .await
                .map(|saved| saved.map_or(CheckedDueUnit::Stale, CheckedDueUnit::Failed))
                .map_err(failed);
            }
        };
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context {
            now: self.now,
            ids: &mut ids,
        };
        let mut service = S4aWakeService::in_transaction(transaction);
        let plan_offer = &fleet_mail::plan_queued_system_message;
        let applied = match self.kind {
            S4aDueKind::Wake => match WakeId::try_from(self.key.0.clone()) {
                Ok(wake_id) => {
                    service
                        .fire_due_wake(&wake_id, self.occurrence, plan_offer, &mut context)
                        .await
                }
                Err(_) => Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                    "engine_due_entries.subject_key",
                )),
            },
            S4aDueKind::Delivery => match DeliveryId::try_from(self.key.0.clone()) {
                Ok(delivery_id) => {
                    service
                        .retry_due_delivery(&delivery_id, self.occurrence, plan_offer, &mut context)
                        .await
                }
                Err(_) => Err(fleet_runtime_ports::workspace_decode_error::corrupt(
                    "engine_due_entries.subject_key",
                )),
            },
        };
        match applied {
            Ok(S4aDueResult::Stale) => Ok(CheckedDueUnit::Stale),
            Ok(S4aDueResult::Applied { offered }) => Ok(CheckedDueUnit::Applied {
                ready: offered,
                retired_recipient: None,
            }),
            // A damaged wake or delivery fails only its own subject, after the rollback.
            Err(StoreFailure::Corrupt { reason }) => {
                Err(S4aDueRollback::Rejected(Box::new(RejectedS4aDue {
                    class: corrupt_class(reason),
                    attempt: previous,
                    work: self,
                })))
            }
            Err(failure) => Err(failed(failure)),
        }
    }
}

impl RejectedS4aDue {
    /// Records the rejection against its subject, unless the attempt moved meanwhile.
    pub async fn charge<T: CentralTransaction>(
        self,
        transaction: &mut T,
        now: EngineTime,
    ) -> Result<Option<FailureRecord>, CheckedDueFailure>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let subject = self.work.subject();
        let observed = observe_checked_attempt(transaction, &subject, now)
            .await
            .map_err(CheckedDueFailure::from_store)?;
        let CheckedAttempt::Ready(previous) = observed else {
            return Ok(None);
        };
        if previous != self.attempt {
            return Ok(None);
        }
        record_checked_attempt(
            transaction,
            &subject,
            previous.as_ref(),
            self.class,
            now,
            self.work.ids.as_ref(),
        )
        .await
        .map_err(CheckedDueFailure::from_store)
    }
}

/// The wake mail message Central's expiry alarm just cancelled.
pub struct ExpiredWakeMail {
    pub(crate) message_id: MessageId,
    pub(crate) now: EngineTime,
    pub(crate) ids: Arc<dyn IdSource>,
}

impl ExpiredWakeMail {
    /// The delivery in flight under that message becomes uncertain; any other is unchanged.
    pub async fn apply<T: CentralTransaction>(self, transaction: &mut T) -> Result<(), StoreFailure>
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context {
            now: self.now,
            ids: &mut ids,
        };
        S4aWakeService::in_transaction(transaction)
            .settle_wake_mail(&self.message_id, WakeMailOutcome::Expired, &mut context)
            .await
            .map(|_| ())
    }
}

/// Applies a receipt and, when it settled a wake mail message, advances the delivery that
/// handed the message off, before the host commits. The engine alarm is recomputed when the
/// delivery moved, since its due entry may have changed.
pub async fn apply_receipt_with_wakes<T: CentralTransaction>(
    transaction: &mut T,
    receipt: RestoredMailReceipt,
    clock: &dyn Clock,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<ApplyReceipt>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let applied =
        fleet_mail::direct_store_writes::apply_receipt(transaction, receipt, clock, ids).await?;
    let mut written = DirectWriteOutcome {
        outcome: applied.outcome.outcome,
        alarm: applied.alarm,
    };
    let Some(settled) = applied.outcome.settled_wake else {
        return Ok(written);
    };
    let outcome = match settled.outcome {
        SettledWakeOutcome::Seen { completed_at } => WakeMailOutcome::Seen { completed_at },
        SettledWakeOutcome::Refused(refusal) => WakeMailOutcome::Refused(refusal),
        SettledWakeOutcome::Expired => WakeMailOutcome::Expired,
    };
    let mut engine_ids = EngineIds(ids);
    let mut context = Context {
        now: settled.settled_at,
        ids: &mut engine_ids,
    };
    let moved = S4aWakeService::in_transaction(transaction)
        .settle_wake_mail(&settled.message_id, outcome, &mut context)
        .await?;
    if moved == WakeMailSettlement::Advanced {
        written.alarm = Some(EngineAlarmPlan::Recompute);
    }
    Ok(written)
}

/// One S4a wake operation from a proven caller, for test fixtures that drive the service
/// through a host before its link operations exist.
#[cfg(feature = "test-support")]
pub struct S4aWakeCommand {
    pub(crate) caller: fleet_wakes::WakeCaller,
    pub(crate) operation: workspace_model::s4a_wake_wire::WakeOperation,
    pub(crate) now: EngineTime,
    pub(crate) ids: Arc<dyn IdSource>,
}

#[cfg(feature = "test-support")]
impl S4aWakeCommand {
    pub async fn apply<T: CentralTransaction>(
        self,
        transaction: &mut T,
    ) -> Result<
        DirectWriteOutcome<workspace_model::s4a_wake_wire::WakeCommandReply>,
        DirectApplyFailure,
    >
    where
        <T::Database as Database>::Arguments: IntoArguments<T::Database>,
        String:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        Option<String>:
            Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
        for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
    {
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context {
            now: self.now,
            ids: &mut ids,
        };
        let reply = S4aWakeService::in_transaction(transaction)
            .execute(&self.caller, self.operation, &mut context)
            .await?;
        Ok(DirectWriteOutcome {
            outcome: reply,
            alarm: Some(EngineAlarmPlan::Recompute),
        })
    }
}
