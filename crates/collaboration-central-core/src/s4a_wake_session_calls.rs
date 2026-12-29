#![deny(clippy::wildcard_enum_match_arm)]
//! A session's own S4a wake calls, applied inside the organization transaction its link call
//! was lent. The caller is the session the link boundary already admitted by its secret: these
//! entrypoints take its address, never a caller from the wire, so an owner never acts through
//! a session's call.
//!
//! A first-fire observation never waits: a wake that has not fired yet answers `timedOut` at
//! once, with a cursor naming the observation, and the session asks again.
use crate::s4a_wake_composition::EngineIds;
use central_engine_model::{Context, EngineTime};
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{IdSource, workspace_decode_error::corrupt};
use fleet_wakes::{FirstFireObservation, S4aWakeService, WakeCaller, WakeRefusalKind};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{SessionRef, WakeId};
use workspace_model::s4a_wake_wire::{
    FirstFireAnswer, FirstFireCursor, FirstFireReply, FirstFireResult, OperationId,
    WakeCommandReply, WakeErrorClass, WakeErrorCode, WakeErrorStage, WakeFieldName, WakeNextAction,
    WakeOperation, WakeOperationError,
};

/// Runs one wake operation for the admitted `session`, at `now`, on the lent transaction.
/// A `StoreFailure` means nothing may be committed.
pub async fn apply_session_wake_command<T: CentralTransaction>(
    tx: &mut T,
    session: SessionRef,
    operation: WakeOperation,
    now: EngineTime,
    ids: &dyn IdSource,
    recipient_standing: fleet_wakes::WakeRecipientLookup<T>,
) -> Result<(WakeCommandReply, bool, Vec<fleet_contracts::WakeChange>), StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let caller = WakeCaller::Session { session };
    let mut engine_ids = EngineIds(ids);
    let mut context = Context {
        now,
        ids: &mut engine_ids,
    };
    let mut service = S4aWakeService::in_transaction(tx);
    let reply = service
        .execute(&caller, operation, &mut context, recipient_standing)
        .await?;
    let refused_recipient = matches!(&reply.result,
    workspace_model::s4a_wake_wire::WakeResult::Failed(error)
        if matches!(error.code, WakeErrorCode::RecipientSessionClosed | WakeErrorCode::RecipientSessionMissing | WakeErrorCode::RecipientSessionEnded)
            || (error.code == WakeErrorCode::NotAuthorized && matches!(
                error.class,
                WakeErrorClass::InvalidRequest { field: WakeFieldName::Target }
            )));
    Ok((reply, refused_recipient, service.into_changes()))
}

/// Where the admitted `session`'s wait on `wake_id` stands at `now`, as the reply to the wait
/// `wait_id` that continued from `after_cursor`.
pub async fn observe_session_first_fire<T: CentralTransaction>(
    tx: &mut T,
    session: SessionRef,
    wait_id: OperationId,
    wake_id: WakeId,
    after_cursor: Option<FirstFireCursor>,
    now: EngineTime,
) -> Result<FirstFireReply, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let caller = WakeCaller::Session { session };
    let observed = S4aWakeService::in_transaction(tx)
        .observe_first_fire(&caller, &wake_id)
        .await?;
    let result = match observed {
        Ok(FirstFireObservation::Settled(answer)) => FirstFireResult::Answered(answer),
        Ok(FirstFireObservation::StillWaiting) => {
            FirstFireResult::Answered(FirstFireAnswer::TimedOut {
                cursor: observation_cursor(now)?,
            })
        }
        Err(refusal) => FirstFireResult::Failed(wait_refusal(&wake_id, refusal)?),
    };
    Ok(FirstFireReply {
        wait_id,
        wake_id,
        after_cursor,
        result,
    })
}

/// The cursor a `timedOut` answer returns: the observation's time on Central's clock.
fn observation_cursor(now: EngineTime) -> Result<FirstFireCursor, StoreFailure> {
    FirstFireCursor::new(format!("obs-{}", now.timestamp_millis()))
        .map_err(|_| corrupt("first fire cursor"))
}

/// A refused wait, as the wire error about the wake waited on.
fn wait_refusal(
    wake_id: &WakeId,
    refusal: WakeRefusalKind,
) -> Result<WakeOperationError, StoreFailure> {
    let (code, stage, next_action) = match refusal {
        WakeRefusalKind::WakeNotFound => (
            WakeErrorCode::WakeNotFound,
            WakeErrorStage::Request,
            WakeNextAction::FixRequest,
        ),
        WakeRefusalKind::NotAuthorized => (
            WakeErrorCode::NotAuthorized,
            WakeErrorStage::Authorization,
            WakeNextAction::AskOwner,
        ),
    };
    WakeOperationError::about_wait(
        wake_id,
        code,
        stage,
        WakeErrorClass::InvalidRequest {
            field: WakeFieldName::WakeId,
        },
        next_action,
    )
    .map_err(|_| corrupt("s4a wake wait error next action"))
}
