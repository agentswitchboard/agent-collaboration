#![deny(clippy::wildcard_enum_match_arm)]
//! The receipt Central records for every S4a wake write, and the rule that answers a repeat
//! (R1): the same caller sending the same request under the same operation id gets the very
//! result Central recorded, refusals included; any other use of the id is a conflict that
//! changes nothing.
use crate::s4a_store_values::{decode_json, encode_json, from_token, time, token};
use crate::s4a_wake_model::WakeCaller;
use crate::s4a_wake_repository::StoredReceipt;
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use workspace_model::operation_content_digest;
use workspace_model::s4a_wake_wire::{
    OperationId, WakeAnswer, WakeOperation, WakeOperationKind, WakeRequestSubject, WakeResult,
};

/// Who sent one write, what it was and which request it carried, as Central compares them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OperationIdentity {
    pub(crate) operation_id: OperationId,
    pub(crate) caller_scope: String,
    pub(crate) kind: WakeOperationKind,
    pub(crate) fingerprint: String,
}

impl OperationIdentity {
    /// The identity of a write; `None` for a read, which records nothing.
    pub(crate) fn of(
        caller: &WakeCaller,
        operation: &WakeOperation,
    ) -> Result<Option<Self>, StoreFailure> {
        let Some(operation_id) = operation.operation_id().filter(|_| operation.is_write()) else {
            return Ok(None);
        };
        Ok(Some(Self {
            operation_id: operation_id.clone(),
            caller_scope: caller_scope(caller)?,
            kind: operation.kind(),
            fingerprint: request_fingerprint(operation)?,
        }))
    }
}

/// The caller as a receipt records it: an agent session, or the owner.
pub(crate) fn caller_scope(caller: &WakeCaller) -> Result<String, StoreFailure> {
    encode_json(caller, "automation_operation_receipts.caller_scope")
}

/// The canonical digest of the whole request, its operation id included.
pub(crate) fn request_fingerprint(operation: &WakeOperation) -> Result<String, StoreFailure> {
    operation_content_digest(operation)
        .map_err(|_| corrupt("automation_operation_receipts.request_fingerprint"))
}

/// One receipt as Central recorded it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RecordedReceipt {
    pub(crate) identity: OperationIdentity,
    pub(crate) result: WakeResult,
    pub(crate) recorded_at: EngineTime,
}

/// What a write does with the receipt already recorded under its operation id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptDecision {
    /// Nothing is recorded: apply the write and record its result.
    Apply,
    /// The same caller sent the same request: return the recorded result, change nothing.
    Replay(WakeResult),
    /// Another caller, kind or request used this id: refuse, change nothing.
    Conflict,
}

/// The idempotency rule, alone and pure.
pub(crate) fn decide_receipt(
    identity: &OperationIdentity,
    recorded: Option<&RecordedReceipt>,
) -> ReceiptDecision {
    let Some(recorded) = recorded else {
        return ReceiptDecision::Apply;
    };
    let same = &recorded.identity;
    if same.operation_id == identity.operation_id
        && same.caller_scope == identity.caller_scope
        && same.kind == identity.kind
        && same.fingerprint == identity.fingerprint
    {
        ReceiptDecision::Replay(recorded.result.clone())
    } else {
        ReceiptDecision::Conflict
    }
}

impl RecordedReceipt {
    pub(crate) fn stored(&self) -> Result<StoredReceipt, StoreFailure> {
        let at = format_utc_millis(self.recorded_at);
        Ok(StoredReceipt {
            operation_id: self.identity.operation_id.as_str().to_owned(),
            caller_scope: self.identity.caller_scope.clone(),
            operation_kind: token(
                &self.identity.kind,
                "automation_operation_receipts.operation_kind",
            )?,
            request_fingerprint: self.identity.fingerprint.clone(),
            reply_json: encode_json(&self.result, "automation_operation_receipts.reply_json")?,
            created_at: at.clone(),
            updated_at: at,
        })
    }
}

impl StoredReceipt {
    pub(crate) fn decode(self) -> Result<RecordedReceipt, StoreFailure> {
        let column = "automation_operation_receipts";
        let kind: WakeOperationKind = from_token(
            &self.operation_kind,
            "automation_operation_receipts.operation_kind",
        )?;
        if !kind.is_write() {
            return Err(corrupt("automation_operation_receipts.operation_kind"));
        }
        let recorded_at = time(&self.created_at, "automation_operation_receipts.created_at")?;
        if time(&self.updated_at, "automation_operation_receipts.updated_at")? != recorded_at {
            return Err(corrupt("automation_operation_receipts.updated_at"));
        }
        let fingerprint_fits = self.request_fingerprint.len() == 64
            && self
                .request_fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase());
        if !fingerprint_fits {
            return Err(corrupt(&format!("{column}.request_fingerprint")));
        }
        decode_json::<WakeCaller>(
            &self.caller_scope,
            "automation_operation_receipts.caller_scope",
        )?;
        let operation_id = OperationId::try_from(self.operation_id.clone())
            .map_err(|_| corrupt("automation_operation_receipts.operation_id"))?;
        let result: WakeResult =
            decode_json(&self.reply_json, "automation_operation_receipts.reply_json")?;
        let names_this_operation = match &result {
            WakeResult::Answered(answer) => {
                answer.recorded_operation_id() == Some(&operation_id)
                    && answered_kind(answer) == Some(kind)
            }
            WakeResult::Failed(error) => error.operation_id.as_ref() == Some(&operation_id),
        };
        if !names_this_operation {
            return Err(corrupt("automation_operation_receipts.reply_json"));
        }
        Ok(RecordedReceipt {
            identity: OperationIdentity {
                operation_id,
                caller_scope: self.caller_scope,
                kind,
                fingerprint: self.request_fingerprint,
            },
            result,
            recorded_at,
        })
    }
}

/// The write an answer can be recorded for; `None` for a read's answer, never recorded.
fn answered_kind(answer: &WakeAnswer) -> Option<WakeOperationKind> {
    match answer {
        WakeAnswer::Created { .. } => Some(WakeOperationKind::Send),
        WakeAnswer::Cancelled { .. } => Some(WakeOperationKind::Cancel),
        WakeAnswer::Paused { .. } => Some(WakeOperationKind::Pause),
        WakeAnswer::Resumed { .. } => Some(WakeOperationKind::Resume),
        // Recorded for the very lifecycle command it answers, never another.
        WakeAnswer::Finished { requested, .. } => Some(requested.kind()),
        WakeAnswer::DeliveryReconciled(_) => Some(WakeOperationKind::DeliveryReconcile),
        WakeAnswer::DeliveryDiscarded { .. } => Some(WakeOperationKind::DeliveryDiscard),
        WakeAnswer::DeliveryRetryScheduled { .. } => Some(WakeOperationKind::RetryDelivery),
        WakeAnswer::RetiredDeliveryDiscarded { .. } => Some(WakeOperationKind::DiscardDelivery),
        WakeAnswer::Listed { .. }
        | WakeAnswer::Shown { .. }
        | WakeAnswer::DeliveriesListed { .. }
        | WakeAnswer::DeliveryShown { .. }
        | WakeAnswer::OperationShown { .. } => None,
    }
}

/// Whether a recorded result can be returned to `subject`: an answer that answers it, or a
/// refusal that concerns it. A receipt that matched by identity but fails this is corrupt.
pub(crate) fn replay_fits(result: &WakeResult, subject: &WakeRequestSubject) -> bool {
    match result {
        WakeResult::Answered(answer) => answer.answers(subject),
        WakeResult::Failed(error) => error.concerns(subject),
    }
}

#[cfg(test)]
#[path = "s4a_operation_receipt_property_test.rs"]
mod property_tests;
