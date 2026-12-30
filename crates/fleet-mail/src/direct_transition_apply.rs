//! Persist one direct-message transition: its row, the sender's notice and its due entry.
use crate::{
    direct_message::{
        DirectLifecycle, DirectMessage, DirectMessageEffect, DirectMessageEvent,
        DirectMessageRefusal, DirectMessageSubject, DirectReducerState, FinalReceipt,
        apply_message_event,
    },
    direct_message_rows::{StoredDirectState, enum_text},
    mail_write_failure::{DirectApplyFailure, require_one_affected_row},
    message_deadline::system_message_deadline,
};
use central_engine_model::{Context, Machine, TransitionError};
use central_storage::StoreFailure;
use fleet_contracts::MailDeliveryReady;
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, apply_due_table_change};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{
    IdSource, stored_values::format_utc_millis, workspace_decode_error::corrupt,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, types::Type,
};
use workspace_ids::{MachineId, MessageId};
use workspace_model::Timestamp;

pub(super) fn encode_mail_json(value: impl serde::Serialize) -> Result<String, StoreFailure> {
    serde_json::to_string(&value).map_err(|_| corrupt("mail_messages.json"))
}

macro_rules! insert_outcome {
    ($emit:ident,$message:ident,$cutoff:expr,$target_session:expr) => {
        $emit!(
            "src/queries/insert_direct_outcome.sql",
            $message.message_id.to_string(),
            encode_mail_json(&$message.sender)?,
            $message.target.machine_id.to_string(),
            encode_mail_json(&$message.target)?,
            encode_mail_json(&$message.body)?,
            format_utc_millis($message.created_at),
            format_utc_millis($message.updated_at),
            format_utc_millis($cutoff),
            $target_session
        )
    };
}
macro_rules! bind_direct_mail_write {
    ($file:literal, $($arg:expr),+ $(,)?) => {
        query::<T::Database>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($arg))+
    };
}
macro_rules! clear_attempt {
    ($emit:ident,$message:expr) => {
        $emit!("src/queries/clear_direct_attempt.sql", $message.to_string())
    };
}

struct ReducerIds<'a>(&'a dyn IdSource);
impl central_engine_model::IdSource for ReducerIds<'_> {
    fn next_id(&mut self) -> uuid::Uuid {
        self.0.new_id()
    }
}

pub(super) enum AppliedTransition {
    Changed {
        ready: Option<MailDeliveryReady>,
        retired_recipient: Option<fleet_contracts::MailClaimRetired>,
    },
    Missing,
    Covered,
    Settled,
}

macro_rules! lifecycle_update {
    ($emit:ident,$row:ident,$prior:expr,$now:expr) => {
        $emit!(
            "src/queries/update_direct_lifecycle.sql",
            $row.tag.to_owned(),
            $row.failure,
            format_utc_millis($now),
            $row.arrived,
            $row.seen,
            $row.still_waiting_notified_at,
            $row.cancel_due_at,
            $row.deadline_settled_at,
            ($prior).subject.id.to_string(),
            ($prior).subject.recipient.to_string(),
            ($prior).lifecycle.storage_tag().to_owned(),
            ($prior).deadline_settled_at.map(format_utc_millis),
            ($prior).still_waiting_notified_at.map(format_utc_millis)
        )
    };
}

pub(super) async fn apply_direct_transition<T: CentralTransaction>(
    tx: &mut T,
    stored: &StoredDirectState,
    recipient: Option<&MachineId>,
    event: DirectMessageEvent,
    now: Timestamp,
    ids: &dyn IdSource,
) -> Result<AppliedTransition, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let row = stored
        .decode_direct_message()
        .map_err(DirectApplyFailure::CorruptObserved)?;
    if recipient.is_some_and(|recipient| recipient != &row.recipient) {
        return Ok(AppliedTransition::Missing);
    }
    use crate::direct_store_sender::{DirectSender, read_direct_sender};
    let sender = read_direct_sender(tx, &row.sender)
        .await
        .map_err(|failure| DirectApplyFailure::CorruptObserved(failure.into()))?;
    let (sender_session, sender_central_session_id) = match sender {
        DirectSender::Session {
            session_id,
            address,
        } => (Some(address), Some(session_id)),
        DirectSender::Person(_) | DirectSender::WorkspaceBot => (None, None),
    };
    let state = DirectReducerState {
        subject: DirectMessageSubject {
            id: row.id,
            sender_session,
            sender_request_id: row.sender_request_id,
            recipient: row.recipient,
            cutoff: row.cutoff,
            still_waiting_mark: row.still_waiting_mark,
            deadline_mark: row.deadline_mark,
        },
        lifecycle: row.lifecycle,
        still_waiting_notified_at: row.still_waiting_notified_at,
        deadline_settled_at: row.deadline_settled_at,
    };
    let (next, effects) = match apply_message_event(
        &state,
        event,
        &mut Context {
            now,
            ids: &mut ReducerIds(ids),
        },
    ) {
        Ok(next) => next,
        Err(
            TransitionError::Stale | TransitionError::Domain(DirectMessageRefusal::AlreadySettled),
        ) => return Ok(AppliedTransition::Settled),
        Err(TransitionError::Domain(DirectMessageRefusal::AlreadyRecorded)) => {
            return Ok(AppliedTransition::Covered);
        }
        Err(
            TransitionError::NotAllowed { .. }
            | TransitionError::Domain(DirectMessageRefusal::InvalidIdentifier),
        ) => return Err(corrupt("mail_messages.transition").into()),
    };
    let encoding = DirectStateUpdate::new(&next)?;
    let result = lifecycle_update!(bind_direct_mail_write, encoding, &state, now)
        .execute(tx.executor())
        .await?;
    require_one_affected_row::<T>(result)?;
    let mut ready = None;
    for DirectMessageEffect::TellSender(message) in effects {
        let cutoff = system_message_deadline(message.created_at)
            .ok_or_else(|| corrupt("mail_messages.delivery_window_ends_at"))?;
        let outcome_target_session = sender_central_session_id.as_ref().map(ToString::to_string);
        let result = insert_outcome!(
            bind_direct_mail_write,
            message,
            cutoff,
            outcome_target_session
        )
        .execute(tx.executor())
        .await?;
        require_one_affected_row::<T>(result)?;
        apply_due_table_change(
            tx,
            &DueTableChange::PublishItem(DueOwnerTiming::at(
                due_key(DueKind::SystemMessageExpiry, &message.message_id),
                cutoff,
            )?),
            now,
        )
        .await?;
        ready = Some((&message).into());
    }
    clear_attempt!(bind_direct_mail_write, state.subject.id)
        .execute(tx.executor())
        .await?;
    let key = due_key(DueKind::DirectMessage, &state.subject.id);
    let due = match DirectMessage::next_due(&next) {
        Some(mark) => DueTableChange::PublishItem(DueOwnerTiming::at(key, mark)?),
        None => DueTableChange::RemoveItem(key),
    };
    apply_due_table_change(tx, &due, now).await?;
    let retired_recipient = (matches!(
        state.lifecycle,
        crate::direct_message::DirectLifecycle::Queued
    ) && (!matches!(
        next.lifecycle,
        crate::direct_message::DirectLifecycle::Queued
    ) || next.deadline_settled_at.is_some()))
    .then_some(fleet_contracts::MailClaimRetired {
        machine_id: state.subject.recipient,
    });
    Ok(AppliedTransition::Changed {
        ready,
        retired_recipient,
    })
}

pub(super) fn due_key(kind: DueKind, id: &MessageId) -> DueItemKey {
    DueItemKey {
        kind,
        subject: central_engine_model::InstanceKey(id.to_string()),
    }
}

struct DirectStateUpdate {
    tag: &'static str,
    failure: Option<String>,
    arrived: Option<String>,
    seen: Option<String>,
    still_waiting_notified_at: Option<String>,
    cancel_due_at: String,
    deadline_settled_at: Option<String>,
}
impl DirectStateUpdate {
    fn new(next: &DirectReducerState) -> Result<Self, StoreFailure> {
        let (seen, failure) = match next.lifecycle {
            DirectLifecycle::Queued | DirectLifecycle::Delivered { .. } => (None, None),
            DirectLifecycle::Final { receipt, .. } => match receipt {
                FinalReceipt::Seen { completed_at } => (Some(completed_at.to_rfc3339()), None),
                FinalReceipt::Refused { reason } => (None, Some(enum_text(reason)?)),
            },
        };
        Ok(Self {
            tag: next.lifecycle.storage_tag(),
            failure,
            arrived: next
                .lifecycle
                .delivered_arrival()
                .map(|arrived_at| arrived_at.to_rfc3339()),
            seen,
            still_waiting_notified_at: next.still_waiting_notified_at.map(format_utc_millis),
            cancel_due_at: format_utc_millis(next.active_mark()),
            deadline_settled_at: next.deadline_settled_at.map(format_utc_millis),
        })
    }
}

#[cfg(test)]
#[path = "direct_transition_apply_test.rs"]
mod tests;
