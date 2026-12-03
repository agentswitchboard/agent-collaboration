//! Checked reads and writes for the existing system-mail receipt entry.
use crate::{
    direct_message_rows::enum_text,
    direct_store_port::ApplyReceipt,
    mail_write_failure::{DirectApplyFailure, require_one_affected_row},
    message_deadline::EXPIRED_24_HOURS,
};
use central_storage::StoreFailure;
use fleet_engine::{DueItemKey, DueKind, DueTableChange, apply_due_table_change};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, query::query, query_as::query_as, types::Type,
};
use workspace_ids::{MachineId, MessageId};
use workspace_model::{
    Timestamp,
    central_mail::{MessageRefusal, ReceiptKind, ReceiptResult},
};

#[derive(sqlx::FromRow)]
struct StoredSystemState {
    state: String,
    failure_reason: Option<String>,
    delivery_window_ends_at: Option<String>,
}

/// Whether Central's clock still lets a queued system message settle on a receipt.
#[derive(Debug, Eq, PartialEq)]
enum ReceiptWindow {
    Open,
    /// The stored deadline has passed. The text guards the expiry write.
    Closed {
        stored_deadline: String,
    },
}

#[derive(Clone, Copy)]
pub(super) enum SystemReceiptKind {
    Notice,
    DeliveryOutcome,
    Wake,
    Automation,
}

impl SystemReceiptKind {
    pub(super) fn decode_storage_tag(tag: &str) -> Result<Self, StoreFailure> {
        match tag {
            "notice" => Ok(Self::Notice),
            "deliveryOutcome" => Ok(Self::DeliveryOutcome),
            "wake" => Ok(Self::Wake),
            "automation" => Ok(Self::Automation),
            _ => Err(corrupt("mail_messages.message_kind")),
        }
    }

    fn storage_tag(self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::DeliveryOutcome => "deliveryOutcome",
            Self::Wake => "wake",
            Self::Automation => "automation",
        }
    }

    /// Notices, delivery outcomes and fired wakes keep a 24-hour delivery window.
    fn has_delivery_window(self) -> bool {
        match self {
            Self::Notice | Self::DeliveryOutcome | Self::Wake => true,
            Self::Automation => false,
        }
    }

    /// Only a fired wake records its session hand-over: its wake delivery is settled from it.
    /// Every other system message answers a `seen` receipt as not applicable.
    fn records_hand_over(self) -> bool {
        match self {
            Self::Wake => true,
            Self::Notice | Self::DeliveryOutcome | Self::Automation => false,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SystemSettlement {
    Queued,
    Delivered,
    /// A wake message's hand-over to its session completed (the Router's `seen` receipt).
    Seen,
    Refused(MessageRefusal),
    Cancelled,
}

impl StoredSystemState {
    fn decode_settlement(&self, kind: SystemReceiptKind) -> Result<SystemSettlement, StoreFailure> {
        match (self.state.as_str(), self.failure_reason.as_deref()) {
            ("queued", None) => Ok(SystemSettlement::Queued),
            ("delivered", None) => Ok(SystemSettlement::Delivered),
            ("seen", None) if kind.records_hand_over() => Ok(SystemSettlement::Seen),
            ("failed", Some(reason)) => {
                serde_json::from_value(serde_json::Value::String(reason.to_owned()))
                    .map(SystemSettlement::Refused)
                    .map_err(|_| corrupt("mail_messages.failure_reason"))
            }
            ("cancelled", None) => Ok(SystemSettlement::Cancelled),
            ("cancelled", Some(reason))
                if matches!(
                    kind,
                    SystemReceiptKind::Notice
                        | SystemReceiptKind::DeliveryOutcome
                        | SystemReceiptKind::Wake
                ) && reason == EXPIRED_24_HOURS =>
            {
                Ok(SystemSettlement::Cancelled)
            }
            _ => Err(corrupt("mail_messages.state")),
        }
    }

    /// Central's clock alone decides the window; the Mac's arrival time never extends it.
    fn receipt_window(
        &self,
        kind: SystemReceiptKind,
        now: Timestamp,
    ) -> Result<ReceiptWindow, StoreFailure> {
        if !kind.has_delivery_window() {
            return Ok(ReceiptWindow::Open);
        }
        let invalid = || corrupt("mail_messages.delivery_window_ends_at");
        let stored = self
            .delivery_window_ends_at
            .as_deref()
            .ok_or_else(invalid)?;
        let deadline = stored.parse::<Timestamp>().map_err(|_| invalid())?;
        // Offer reads compare the stored text, so only its canonical form is valid.
        if format_utc_millis(deadline) != stored {
            return Err(invalid());
        }
        Ok(if now >= deadline {
            ReceiptWindow::Closed {
                stored_deadline: stored.to_owned(),
            }
        } else {
            ReceiptWindow::Open
        })
    }
}

macro_rules! system_state_query {
    ($emit:ident,$message:expr,$target:expr,$kind:expr) => {
        $emit!(
            "src/queries/read_system_receipt_state.sql",
            $message.to_string(),
            $target.to_string(),
            $kind.to_owned()
        )
    };
}
macro_rules! system_update_query {
    ($emit:ident,$message:expr,$target:expr,$kind:expr,$state:expr,$failure:expr,$now:expr) => {
        $emit!(
            "src/queries/apply_system_receipt.sql",
            $state.to_owned(),
            $failure,
            format_utc_millis($now),
            $message.to_string(),
            $target.to_string(),
            $kind.to_owned(),
            format_utc_millis($now)
        )
    };
}
macro_rules! system_seen_query {
    ($emit:ident,$message:expr,$target:expr,$prior:expr,$completed:expr,$now:expr) => {
        $emit!(
            "src/queries/apply_system_seen.sql",
            format_utc_millis($completed),
            format_utc_millis($now),
            $message.to_string(),
            $target.to_string(),
            $prior.to_owned()
        )
    };
}
macro_rules! system_expiry_query {
    ($emit:ident,$message:expr,$target:expr,$kind:expr,$deadline:expr,$now:expr) => {
        $emit!(
            "src/queries/expire_system_receipt.sql",
            EXPIRED_24_HOURS.to_owned(),
            format_utc_millis($now),
            $message.to_string(),
            $target.to_string(),
            $kind.to_owned(),
            $deadline.to_owned()
        )
    };
}
pub(super) async fn settle_system_receipt<T: CentralTransaction>(
    transaction: &mut T,
    message: &MessageId,
    target: &MachineId,
    kind: SystemReceiptKind,
    receipt: ReceiptKind,
    now: Timestamp,
) -> Result<ApplyReceipt, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let (incoming, next_tag, refusal, seen_at) = match receipt {
        ReceiptKind::Delivered { .. } => (SystemSettlement::Delivered, "delivered", None, None),
        ReceiptKind::Refused { reason } => (
            SystemSettlement::Refused(reason),
            "failed",
            Some(enum_text(reason)?),
            None,
        ),
        ReceiptKind::Seen { completed_at } if kind.records_hand_over() => {
            (SystemSettlement::Seen, "seen", None, Some(completed_at))
        }
        ReceiptKind::Seen { .. } => {
            return Ok(ApplyReceipt::Stop(ReceiptResult::NotApplicable));
        }
    };
    macro_rules! bind_system_settlement_read {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            query_as::<T::Database, StoredSystemState>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($arg))+
        };
    }
    let stored: Option<StoredSystemState> = system_state_query!(
        bind_system_settlement_read,
        message,
        target,
        kind.storage_tag()
    )
    .fetch_optional(transaction.executor())
    .await?;
    let Some(stored) = stored else {
        return Ok(ApplyReceipt::Stop(ReceiptResult::NoSuchMessage));
    };
    let settlement = stored.decode_settlement(kind)?;
    macro_rules! bind_system_settlement_write {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            query::<T::Database>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($arg))+
        };
    }
    // The Router keeps a wake in its inbox first (`delivered`) and hands it to the session
    // after: the hand-over still settles a message already in the Router's custody.
    if let (SystemSettlement::Delivered, Some(completed_at)) = (settlement, seen_at) {
        let written = system_seen_query!(
            bind_system_settlement_write,
            message,
            target,
            "delivered",
            completed_at,
            now
        )
        .execute(transaction.executor())
        .await?;
        require_one_affected_row::<T>(written)?;
        return Ok(ApplyReceipt::Applied {
            ready: None,
            retired_recipient: None,
        });
    }
    if settlement != SystemSettlement::Queued {
        return Ok(ApplyReceipt::Stop(if settlement == incoming {
            ReceiptResult::Recorded
        } else {
            ReceiptResult::AlreadySettled
        }));
    }
    if let ReceiptWindow::Closed { stored_deadline } = stored.receipt_window(kind, now)? {
        // The expiry alarm has not run yet. Settle the expiry here, in the
        // receipt's committed transaction, so a late receipt cannot win.
        let expired = system_expiry_query!(
            bind_system_settlement_write,
            message,
            target,
            kind.storage_tag(),
            stored_deadline,
            now
        )
        .execute(transaction.executor())
        .await?;
        require_one_affected_row::<T>(expired)?;
        retire_system_expiry(transaction, message, now).await?;
        return Ok(ApplyReceipt::Stop(ReceiptResult::AlreadySettled));
    }
    let written = match seen_at {
        Some(completed_at) => {
            system_seen_query!(
                bind_system_settlement_write,
                message,
                target,
                "queued",
                completed_at,
                now
            )
            .execute(transaction.executor())
            .await?
        }
        None => {
            system_update_query!(
                bind_system_settlement_write,
                message,
                target,
                kind.storage_tag(),
                next_tag,
                refusal,
                now
            )
            .execute(transaction.executor())
            .await?
        }
    };
    require_one_affected_row::<T>(written)?;
    retire_system_expiry(transaction, message, now).await?;
    // System writers continue to rely on the post-event completion for publication.
    Ok(ApplyReceipt::Applied {
        ready: None,
        retired_recipient: None,
    })
}

async fn retire_system_expiry<T: CentralTransaction>(
    transaction: &mut T,
    message: &MessageId,
    now: Timestamp,
) -> Result<(), DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    apply_due_table_change(
        transaction,
        &DueTableChange::RemoveItem(DueItemKey {
            kind: DueKind::SystemMessageExpiry,
            subject: central_engine_model::InstanceKey(message.to_string()),
        }),
        now,
    )
    .await?;
    Ok(())
}

#[cfg(test)]
#[path = "system_receipt_settlement_test.rs"]
mod tests;
