//! Checked direct writes. Each operation is evaluated within the lent transaction.
use crate::{
    direct_message::{
        DirectLifecycle, DirectMessage, DirectMessageEffect, DirectMessageEvent,
        DirectMessageRefusal, DirectMessageSubject, DirectReducerState, FinalReceipt,
        apply_message_event,
    },
    direct_message_rows::enum_text,
    direct_store_port::{AdmittedDirectSend, DirectSendResult, SettledReceiptOutcome},
    direct_store_reads::{StoredDirectState, read_stored_direct_message},
    mail_write_failure::require_one_affected_row,
    message_deadline::{
        delivery_window_ends_at, direct_deadline_occurrence, system_message_deadline,
    },
    system_receipt_settlement::{SystemReceiptKind, settle_system_receipt},
    wake_mail_settlement::AppliedReceipt,
};
use central_engine_model::{Context, Machine, TransitionError};
use central_storage::{EngineAlarmPlan, StoreFailure};
use fleet_contracts::MailDeliveryReady;
use fleet_contracts::{AttachmentGeneration, EnrollmentId};
use fleet_engine::{DueItemKey, DueKind, DueOwnerTiming, DueTableChange, apply_due_table_change};
use fleet_lent_transaction::CentralTransaction;
use fleet_request_log::{
    RetainRequest, prune_expired_organization_requests, upsert_organization_request_answer,
};
use fleet_runtime_ports::{
    IdSource, stored_values::format_utc_millis, workspace_decode_error::corrupt,
};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{MachineId, MessageId};
use workspace_model::{
    Timestamp,
    central_mail::{
        CentralMailAnswer, CentralMailResult, MessageBody, MessageRecord, MessageSender,
        MessageState, ReceiptResult,
    },
};

pub use crate::mail_write_failure::DirectApplyFailure;

/// Host plumbing consumes the owner's outcome and the existing typed alarm directive.
pub struct DirectWriteOutcome<A> {
    pub outcome: A,
    pub alarm: Option<EngineAlarmPlan>,
}

impl<A> DirectWriteOutcome<A> {
    pub(super) fn without_alarm_recompute(outcome: A) -> Self {
        Self {
            outcome,
            alarm: None,
        }
    }
    pub(super) fn with_alarm_recompute(outcome: A) -> Self {
        Self {
            outcome,
            alarm: Some(EngineAlarmPlan::Recompute),
        }
    }
}

fn encode_mail_json(value: impl serde::Serialize) -> Result<String, StoreFailure> {
    serde_json::to_string(&value).map_err(|_| corrupt("mail_messages.json"))
}

macro_rules! insert_send {
    ($emit:ident,$message:ident,$mark:expr,$request:expr,$cutoff:expr,$target_session:expr) => {
        $emit!(
            "src/queries/insert_direct_send.sql",
            $message.message_id.to_string(),
            encode_mail_json(&$message.sender)?,
            $message.target.machine_id.to_string(),
            encode_mail_json(&$message.target)?,
            encode_mail_json(&$message.body)?,
            format_utc_millis($message.created_at),
            format_utc_millis($message.updated_at),
            format_utc_millis($mark),
            $request.to_string(),
            format_utc_millis($cutoff),
            $target_session
        )
    };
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
macro_rules! bind_receipt_projection {
    ($file:literal, $($arg:expr),+ $(,)?) => {
        query_as::<T::Database, _>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($arg))+
    };
}
pub async fn apply_direct_send<T: CentralTransaction>(
    tx: &mut T,
    command: AdmittedDirectSend,
) -> Result<DirectWriteOutcome<DirectSendResult>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    &'static str: ColumnIndex<<T::Database as Database>::Row>,
{
    let target = command.send.to;
    let message_id: MessageId = command
        .ids
        .new_id()
        .to_string()
        .try_into()
        .map_err(|_| corrupt("minted id"))?;
    let message = MessageRecord {
        message_id: message_id.clone(),
        sender: MessageSender::Actor(command.caller.clone()),
        target,
        body: MessageBody::Direct {
            body: command.send.body,
            delivery: command.send.delivery,
            reply_to: command.send.reply_to,
        },
        state: MessageState::Queued,
        source: None,
        created_at: command.accepted_at,
        updated_at: command.accepted_at,
    };
    let cutoff = delivery_window_ends_at(command.sent_at, command.accepted_at)
        .ok_or_else(|| corrupt("mail_messages.delivery_window_ends_at"))?;
    let mark =
        direct_deadline_occurrence(cutoff).ok_or_else(|| corrupt("mail_messages.cancel_due_at"))?;
    let timing = DueOwnerTiming::at(due_key(DueKind::DirectMessage, &message_id), mark)
        .map_err(|_| corrupt("mail_messages.cancel_due_at"))?;
    if let Some(confirmation) = command.confirmation {
        fleet_engine::apply_guarded_statements(tx, vec![confirmation]).await?;
    }
    let target_session = command
        .target_central_session_id
        .as_ref()
        .map(ToString::to_string);
    let result = insert_send!(
        bind_direct_mail_write,
        message,
        mark,
        command.request.request_id,
        cutoff,
        target_session
    )
    .execute(tx.executor())
    .await?;
    require_one_affected_row::<T>(result)?;
    apply_due_table_change(
        tx,
        &DueTableChange::PublishItem(timing),
        command.accepted_at,
    )
    .await?;
    let reply = CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: message_id.clone(),
    });
    let decision = DirectSendResult::Committed {
        message_id,
        ready: (&message).into(),
    };
    let result = upsert_organization_request_answer(
        tx,
        RetainRequest {
            request_id: &command.request.request_id,
            caller: &command.caller,
            digest: &command.request.digest,
            answer: encode_mail_json(reply)?,
            at: command.accepted_at,
        },
    )
    .await?;
    if result != 1 {
        return Err(DirectApplyFailure::Conflict);
    }
    prune_expired_organization_requests(tx, command.request.cutoff).await?;
    Ok(DirectWriteOutcome::with_alarm_recompute(decision))
}

#[derive(sqlx::FromRow)]
struct StoredReceiptRoute {
    target_machine_id: String,
    target_central_session_id: Option<String>,
    message_kind: String,
    current_machine_id: Option<String>,
    current_enrollment_id: Option<String>,
    attachment_generation: Option<i64>,
    session_state: Option<String>,
    enrollment_state: Option<String>,
    enrollment_ended_at: Option<String>,
}
macro_rules! route_query {
    ($emit:ident,$message:expr) => {
        $emit!("src/queries/read_receipt_target.sql", $message.to_string())
    };
}
macro_rules! clear_attempt {
    ($emit:ident,$message:expr) => {
        $emit!("src/queries/clear_direct_attempt.sql", $message.to_string())
    };
}

enum WakeReceiptRoute {
    TakeAsSent,
    EndAsUncertain,
    Reject,
}

fn is_wake_last_word(kind: &workspace_model::central_mail::ReceiptKind) -> bool {
    matches!(
        kind,
        workspace_model::central_mail::ReceiptKind::Seen { .. }
            | workspace_model::central_mail::ReceiptKind::Refused { .. }
            | workspace_model::central_mail::ReceiptKind::NotKnown {}
    )
}

fn classify_wake_final_receipt(
    row: &StoredReceiptRoute,
    stored_target_machine: &MachineId,
    caller_machine: &MachineId,
    caller_enrollment: &EnrollmentId,
    receipt_generation: Option<AttachmentGeneration>,
) -> Result<WakeReceiptRoute, DirectApplyFailure> {
    if let (
        Some(current_machine_raw),
        Some(current_enrollment_raw),
        Some(current_generation_raw),
        Some(session_state),
        Some(enrollment_state),
        None,
    ) = (
        row.current_machine_id.as_deref(),
        row.current_enrollment_id.as_deref(),
        row.attachment_generation,
        row.session_state.as_deref(),
        row.enrollment_state.as_deref(),
        row.enrollment_ended_at.as_deref(),
    ) {
        let current_machine: MachineId = current_machine_raw
            .parse()
            .map_err(|_| corrupt("actor_machine_sessions.current_machine_id"))?;
        let current_enrollment: EnrollmentId =
            EnrollmentId::try_from(current_enrollment_raw.to_owned())
                .map_err(|_| corrupt("actor_machine_sessions.current_enrollment_id"))?;
        let current_generation = AttachmentGeneration::try_from(current_generation_raw)
            .map_err(|_| corrupt("actor_machine_sessions.attachment_generation"))?;
        let same_attachment = enrollment_state == "enrolled"
            && current_machine == *caller_machine
            && current_enrollment == *caller_enrollment
            && receipt_generation == Some(current_generation);
        if same_attachment && matches!(session_state, "active" | "closed") {
            return Ok(WakeReceiptRoute::TakeAsSent);
        }
    }
    if stored_target_machine == caller_machine {
        Ok(WakeReceiptRoute::EndAsUncertain)
    } else {
        Ok(WakeReceiptRoute::Reject)
    }
}

pub(crate) async fn apply_checked_receipt<T: CentralTransaction>(
    tx: &mut T,
    caller_machine: MachineId,
    caller_enrollment: EnrollmentId,
    message_id: &MessageId,
    receipt_payload: crate::MailReceiptPayload,
    applying_time: Timestamp,
    ids: &dyn IdSource,
) -> Result<DirectWriteOutcome<AppliedReceipt>, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<i64>: Type<T::Database> + for<'r> Decode<'r, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let row: Option<StoredReceiptRoute> = route_query!(bind_receipt_projection, message_id)
        .fetch_optional(tx.executor())
        .await?;
    let Some(row) = row else {
        return Ok(DirectWriteOutcome::without_alarm_recompute(
            SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
        ));
    };
    let stored_target_machine: MachineId = row
        .target_machine_id
        .parse()
        .map_err(|_| corrupt("mail_messages.target_machine_id"))?;
    let mut receipt = receipt_payload.kind;
    if row.target_central_session_id.is_some() {
        if row.message_kind == "wake" && is_wake_last_word(&receipt) {
            match classify_wake_final_receipt(
                &row,
                &stored_target_machine,
                &caller_machine,
                &caller_enrollment,
                receipt_payload.target_generation,
            )? {
                WakeReceiptRoute::TakeAsSent => {}
                WakeReceiptRoute::EndAsUncertain => {
                    receipt = workspace_model::central_mail::ReceiptKind::NotKnown {};
                }
                WakeReceiptRoute::Reject => {
                    return Ok(DirectWriteOutcome::without_alarm_recompute(
                        SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
                    ));
                }
            }
        } else {
            let (
                Some(current_machine_raw),
                Some(current_enrollment_raw),
                Some(current_generation_raw),
                Some(session_state),
                Some(enrollment_state),
                None,
            ) = (
                row.current_machine_id,
                row.current_enrollment_id,
                row.attachment_generation,
                row.session_state,
                row.enrollment_state,
                row.enrollment_ended_at,
            )
            else {
                return Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
                ));
            };
            let current_machine: MachineId = current_machine_raw
                .parse()
                .map_err(|_| corrupt("actor_machine_sessions.current_machine_id"))?;
            let current_enrollment: EnrollmentId =
                EnrollmentId::try_from(current_enrollment_raw)
                    .map_err(|_| corrupt("actor_machine_sessions.current_enrollment_id"))?;
            let current_generation = AttachmentGeneration::try_from(current_generation_raw)
                .map_err(|_| corrupt("actor_machine_sessions.attachment_generation"))?;
            // The same attachment can refuse a pending offer or acknowledge reading a direct
            // message kept before Close. Wake last words (seen, refused, notKnown) are routed
            // above by `classify_wake_final_receipt` so a wake already handed to the Mac settles
            // even after Close or reattachment instead of stalling repeating wakes.
            let closed_receipt = session_state == "closed"
                && matches!(
                    (row.message_kind.as_str(), &receipt),
                    (
                        "direct",
                        workspace_model::central_mail::ReceiptKind::Seen { .. }
                    ) | (
                        _,
                        workspace_model::central_mail::ReceiptKind::Refused {
                            reason: workspace_model::central_mail::MessageRefusal::SessionClosed
                        }
                    )
                );
            if (session_state != "active" && !closed_receipt)
                || enrollment_state != "enrolled"
                || current_machine != caller_machine
                || current_enrollment != caller_enrollment
                || receipt_payload.target_generation != Some(current_generation)
            {
                return Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
                ));
            }
        }
    } else if stored_target_machine != caller_machine || receipt_payload.target_generation.is_some()
    {
        return Ok(DirectWriteOutcome::without_alarm_recompute(
            SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
        ));
    }
    match row.message_kind.as_str() {
        "direct" => {
            if matches!(
                receipt,
                workspace_model::central_mail::ReceiptKind::NotKnown {}
            ) {
                return Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::NotApplicable).into(),
                ));
            }
            let Some(stored) = read_stored_direct_message(tx, message_id).await? else {
                return Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
                ));
            };
            match apply_direct_transition(
                tx,
                &stored,
                Some(&stored_target_machine),
                DirectMessageEvent::Receipt(receipt),
                applying_time,
                ids,
            )
            .await?
            {
                AppliedTransition::Changed {
                    ready,
                    retired_recipient,
                } => Ok(DirectWriteOutcome::with_alarm_recompute(
                    SettledReceiptOutcome::Applied {
                        ready,
                        retired_recipient: retired_recipient.map(|_| {
                            fleet_contracts::MailClaimRetired {
                                machine_id: caller_machine,
                            }
                        }),
                    }
                    .into(),
                )),
                AppliedTransition::Missing => Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into(),
                )),
                AppliedTransition::Covered => Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::Recorded).into(),
                )),
                AppliedTransition::Settled => Ok(DirectWriteOutcome::without_alarm_recompute(
                    SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled).into(),
                )),
            }
        }
        stored_kind => {
            let kind = SystemReceiptKind::decode_storage_tag(stored_kind)?;
            let applied = settle_system_receipt(
                tx,
                message_id,
                &stored_target_machine,
                kind,
                receipt,
                applying_time,
            )
            .await?;
            Ok(DirectWriteOutcome::without_alarm_recompute(applied))
        }
    }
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
            $row.deadline_settled_at,
            ($prior).subject.id.to_string(),
            ($prior).subject.recipient.to_string(),
            ($prior).lifecycle.storage_tag().to_owned(),
            ($prior).deadline_settled_at.map(format_utc_millis)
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
            mark: row.mark,
        },
        lifecycle: row.lifecycle,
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

fn due_key(kind: DueKind, id: &MessageId) -> DueItemKey {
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
            deadline_settled_at: next.deadline_settled_at.map(format_utc_millis),
        })
    }
}

/// Only the authenticated recipient can supply evidence. Nothing here changes a receipt,
/// the due rows, the delivery window or the time of the last lifecycle transition.
pub async fn report_message_waits<T: CentralTransaction>(
    tx: &mut T,
    recipient: &MachineId,
    reports: &[workspace_model::message_wait::MessageWaitReport],
    now: Timestamp,
) -> Result<(), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'value> Encode<'value, T::Database>,
{
    for report in reports {
        query::<T::Database>(include_str!("queries/report_message_wait.sql"))
            .bind(enum_text(report.reason)?)
            .bind(format_utc_millis(report.observed_at))
            .bind(report.message_id.to_string())
            .bind(recipient.to_string())
            .bind(format_utc_millis(now))
            .execute(tx.executor())
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "direct_store_writes_test.rs"]
mod tests;
