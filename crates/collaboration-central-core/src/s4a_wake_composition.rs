//! Core composes S4a wakes with mail: only Core may use both owners. The host lends one
//! organization transaction per unit of work and commits or rolls it back; every write here
//! happens inside that loan.
//!
//! - A due S4a wake fires, or a due delivery is retried or found expired, under its own
//!   `s4a_wake` or `s4a_wake_delivery` attempt record: a damaged row is charged to that one
//!   subject and never stops the others. A hand-off reaches the Router only through a queued
//!   offer, and only while the host holds a live link to that Router.
//! - A receipt that settles a wake mail message advances the delivery that handed it off in
//!   the receipt's own transaction (see `s4a_wake_receipts`).
//! - An offer Central expires advances its delivery right after the expiry commits. When
//!   Central's expiry of the offer has not run by the window end, the delivery's own due row
//!   expires the offer through the mail owner's planner and settles the delivery, in one
//!   transaction.
//! - Every unit reads the injected clock inside the transaction the host lent it, after any
//!   wait for the host's write lock, so a unit that waited never acts on the time it was
//!   dispatched at (a retry that waited past its wake's end is discarded, not offered).
use central_engine_model::{
    Context, EngineTime, FailureRecord, InstanceKey, ItemFailureClass, MachineKind,
};
use central_storage::{CorruptReason, StoreFailure};
use fleet_contracts::EngineSubject;
use fleet_engine::{
    CheckedAttempt, CheckedDueFailure, CheckedDueUnit, DueItemKey, DueKind, due_item_occurrence,
    observe_checked_attempt, record_checked_attempt,
};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{Clock, IdSource};
use fleet_wakes::{DeliveryPorts, MachineConnected, S4aDueResult, S4aWakeService, WakeMailOutcome};
use futures_util::future::BoxFuture;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use std::sync::Arc;
use workspace_ids::{MachineId, MessageId, WakeId};
use workspace_model::automation_timing::DeliveryId;

#[path = "s4a_wake_receipts.rs"]
mod receipts;
pub use receipts::apply_receipt_batch_with_wakes;
#[cfg(feature = "test-support")]
pub use receipts::{S4aWakeCommand, fail_receipt_batch_after_first_step};

/// The host's loan of one organization transaction to Core's S4a work.
pub trait S4aWakeTransactions: Send + Sync {
    /// Applies one due S4a row and commits it, or rolls it back and returns the rejection.
    fn apply_due(
        &self,
        work: S4aDueWork,
    ) -> BoxFuture<'_, Result<S4aDueApplied, CheckedDueFailure>>;

    /// Charges a rejection the host rolled back to its own subject, in a fresh transaction,
    /// at the time read inside it.
    fn charge_rejected_due(
        &self,
        rejected: Box<RejectedS4aDue>,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>>;

    /// Advances the delivery of an offer Central just expired, and commits.
    fn settle_expired_mail(
        &self,
        work: ExpiredWakeMail,
    ) -> BoxFuture<'_, Result<Vec<fleet_contracts::WakeChange>, StoreFailure>>;

    /// Whether this host holds a live link to the Router `machine_id` now: a hand-off to a
    /// Router that is not connected is known not submitted, and retried at the next mark.
    fn is_machine_connected(&self, machine_id: &MachineId) -> bool;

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
pub(crate) struct EngineIds<'source>(pub(crate) &'source dyn IdSource);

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

    fn due_kind(self) -> DueKind {
        match self {
            Self::Wake => DueKind::S4aWake,
            Self::Delivery => DueKind::S4aWakeDelivery,
        }
    }
}

/// The attempt record an S4a wake's due row runs under, its unreadable row included.
pub(crate) fn s4a_wake_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: S4aDueKind::Wake.machine_kind(),
        key,
    }
}

/// The attempt record an S4a delivery's due row runs under, its unreadable row included.
pub(crate) fn s4a_delivery_subject(key: InstanceKey) -> EngineSubject {
    EngineSubject {
        kind: S4aDueKind::Delivery.machine_kind(),
        key,
    }
}

/// One due S4a row, with Central's injected clock and ids it is applied with. The time is
/// read from the clock only inside the lent transaction, never when the row is dispatched.
pub struct S4aDueWork {
    pub(crate) kind: S4aDueKind,
    pub(crate) key: InstanceKey,
    pub(crate) occurrence: EngineTime,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}

/// The injected clock's time, read inside the transaction that acts on it.
pub(crate) fn transaction_now(clock: &dyn Clock) -> Result<EngineTime, StoreFailure> {
    EngineTime::from_timestamp_millis(clock.now().unix_millis())
        .ok_or_else(|| fleet_runtime_ports::workspace_decode_error::corrupt("clock"))
}

/// One applied S4a due unit, and whether a wake fired an occurrence as a new delivery.
pub struct S4aDueApplied {
    pub(crate) changes: Vec<fleet_contracts::WakeChange>,
    pub unit: CheckedDueUnit<Box<RejectedS4aDue>>,
    pub fired: bool,
}

/// A due unit rolled back, charged afterwards to its own subject while its due row still
/// stands for the same occurrence.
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
    pub fn after_rollback(self) -> Result<S4aDueApplied, CheckedDueFailure> {
        match self {
            Self::Rejected(rejected) => Ok(S4aDueApplied {
                changes: Vec::new(),
                unit: CheckedDueUnit::Rejected(rejected),
                fired: false,
            }),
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

fn applied(unit: CheckedDueUnit<Box<RejectedS4aDue>>, fired: bool) -> S4aDueApplied {
    S4aDueApplied {
        unit,
        fired,
        changes: Vec::new(),
    }
}

impl S4aDueWork {
    fn subject(&self) -> EngineSubject {
        EngineSubject {
            kind: self.kind.machine_kind(),
            key: self.key.clone(),
        }
    }

    fn rejected(self, attempt: Option<FailureRecord>, class: ItemFailureClass) -> S4aDueRollback {
        S4aDueRollback::Rejected(Box::new(RejectedS4aDue {
            work: self,
            attempt,
            class,
        }))
    }

    /// Applies the row under its own attempt record on the lent transaction.
    pub async fn apply<T: CentralTransaction>(
        self,
        transaction: &mut T,
        machine_connected: MachineConnected<'_>,
    ) -> Result<S4aDueApplied, S4aDueRollback>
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
        // Read after the host's write lock was taken: a unit that waited acts on now.
        let now = transaction_now(self.clock.as_ref()).map_err(failed)?;
        let subject = self.subject();
        let previous = match observe_checked_attempt(transaction, &subject, now)
            .await
            .map_err(failed)?
        {
            CheckedAttempt::Deferred => return Ok(applied(CheckedDueUnit::Stale, false)),
            CheckedAttempt::Ready(previous) => previous,
            CheckedAttempt::Corrupt(class) => {
                return record_checked_attempt(
                    transaction,
                    &subject,
                    None,
                    class,
                    now,
                    self.ids.as_ref(),
                )
                .await
                .map(|saved| {
                    applied(
                        saved.map_or(CheckedDueUnit::Stale, CheckedDueUnit::Failed),
                        false,
                    )
                })
                .map_err(failed);
            }
        };
        let mut ids = EngineIds(self.ids.as_ref());
        let mut context = Context { now, ids: &mut ids };
        let ports = DeliveryPorts {
            plan_offer: &fleet_mail::plan_queued_system_message_for_session,
            expire_offer: &fleet_mail::plan_wake_offer_expiry,
            machine_connected,
        };
        let mut service = S4aWakeService::in_transaction(transaction);
        let subject_key = || {
            fleet_runtime_ports::workspace_decode_error::corrupt("engine_due_entries.subject_key")
        };
        let result = match self.kind {
            S4aDueKind::Wake => match WakeId::try_from(self.key.0.clone()) {
                Ok(wake_id) => {
                    service
                        .fire_due_wake(&wake_id, self.occurrence, ports, &mut context)
                        .await
                }
                Err(_) => Err(subject_key()),
            },
            S4aDueKind::Delivery => match DeliveryId::try_from(self.key.0.clone()) {
                Ok(delivery_id) => {
                    service
                        .handle_due_delivery(&delivery_id, self.occurrence, ports, &mut context)
                        .await
                }
                Err(_) => Err(subject_key()),
            },
        };
        match result {
            Ok(S4aDueResult::Stale) => Ok(applied(CheckedDueUnit::Stale, false)),
            Ok(S4aDueResult::Applied { offered, fired }) => Ok(S4aDueApplied {
                changes: service.into_changes(),
                unit: CheckedDueUnit::Applied {
                    ready: offered,
                    retired_recipient: None,
                },
                fired,
            }),
            // A damaged wake or delivery fails only its own subject, after the rollback.
            Err(StoreFailure::Corrupt { reason }) => {
                Err(self.rejected(previous, corrupt_class(reason)))
            }
            Err(failure) => Err(failed(failure)),
        }
    }
}

impl RejectedS4aDue {
    /// Records the rejection against its subject, unless the subject's attempt or its due row
    /// moved meanwhile: a row repaired, rescheduled or removed after the rollback is new work,
    /// and the old occurrence's failure is never charged to it. The charge is timed by the
    /// clock read inside this transaction.
    pub async fn charge<T: CentralTransaction>(
        self,
        transaction: &mut T,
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
        let now =
            transaction_now(self.work.clock.as_ref()).map_err(CheckedDueFailure::from_store)?;
        let key = DueItemKey {
            kind: self.work.kind.due_kind(),
            subject: self.work.key.clone(),
        };
        let standing = due_item_occurrence(transaction, &key)
            .await
            .map_err(CheckedDueFailure::from_store)?;
        if standing != Some(self.work.occurrence.timestamp_millis()) {
            return Ok(None);
        }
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

#[cfg(test)]
#[path = "s4a_wake_composition_test.rs"]
mod tests;

/// The wake mail message Central's expiry alarm just cancelled.
pub struct ExpiredWakeMail {
    pub(crate) message_id: MessageId,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) ids: Arc<dyn IdSource>,
}

impl ExpiredWakeMail {
    /// The delivery in flight under that message becomes uncertain; any other is unchanged.
    pub async fn apply<T: CentralTransaction>(
        self,
        transaction: &mut T,
    ) -> Result<Vec<fleet_contracts::WakeChange>, StoreFailure>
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
            now: transaction_now(self.clock.as_ref())?,
            ids: &mut ids,
        };
        let mut service = S4aWakeService::in_transaction(transaction);
        service
            .settle_wake_mail(&self.message_id, WakeMailOutcome::Expired, &mut context)
            .await?;
        Ok(service.into_changes())
    }
}
