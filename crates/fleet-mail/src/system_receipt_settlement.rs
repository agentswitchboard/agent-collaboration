//! Checked reads and writes for the existing system-mail receipt entry.
use crate::{
    direct_message_rows::enum_text,
    direct_store_port::SettledReceiptOutcome,
    mail_write_failure::{DirectApplyFailure, require_one_affected_row},
    message_deadline::EXPIRED_24_HOURS,
    wake_mail_settlement::{
        AppliedReceipt, HeldWakeNotKnown, HeldWakeRefusal, SettledWakeOutcome, WakeMailSettled,
    },
};
use central_engine_model::supported_time;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SystemSettlement {
    Queued,
    Delivered,
    /// A wake message's hand-over to its session completed (the Router's `seen` receipt).
    Seen,
    Refused(MessageRefusal),
    Cancelled,
}

/// What an incoming receipt asks of a system message, decided before the message is read.
#[derive(Debug, Eq, PartialEq)]
enum IncomingReceipt {
    Settle {
        settlement: SystemSettlement,
        next_tag: &'static str,
        refusal: Option<String>,
        /// A wake's session hand-over time, written as `seen_completed_at`.
        seen_at: Option<Timestamp>,
    },
    /// The Router reported that its session hand-over of a held wake ended without a known
    /// outcome; Central leaves the mail row as `delivered` and lets the wake composer settle
    /// the delivery in the same transaction.
    NotKnown,
    /// Answered without reading or writing the message.
    Answer(ReceiptResult),
}

impl IncomingReceipt {
    fn classify(kind: SystemReceiptKind, receipt: ReceiptKind) -> Result<Self, StoreFailure> {
        Ok(match receipt {
            ReceiptKind::Delivered { .. } => Self::Settle {
                settlement: SystemSettlement::Delivered,
                next_tag: "delivered",
                refusal: None,
                seen_at: None,
            },
            ReceiptKind::Refused { reason } => Self::Settle {
                settlement: SystemSettlement::Refused(reason),
                next_tag: "failed",
                refusal: Some(enum_text(reason)?),
                seen_at: None,
            },
            ReceiptKind::Seen { .. } if !kind.records_hand_over() => {
                Self::Answer(ReceiptResult::NotApplicable)
            }
            // A hand-over time outside Central's portable range could never be read back as
            // the wake delivery's evidence, so it applies to nothing and nothing is written.
            ReceiptKind::Seen { completed_at } if !supported_time(completed_at) => {
                Self::Answer(ReceiptResult::NotApplicable)
            }
            ReceiptKind::Seen { completed_at } => Self::Settle {
                settlement: SystemSettlement::Seen,
                next_tag: "seen",
                refusal: None,
                seen_at: Some(completed_at),
            },
            ReceiptKind::NotKnown {} if !kind.records_hand_over() => {
                Self::Answer(ReceiptResult::NotApplicable)
            }
            ReceiptKind::NotKnown {} => Self::NotKnown,
        })
    }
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
) -> Result<AppliedReceipt, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    Option<String>:
        Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let classified = IncomingReceipt::classify(kind, receipt)?;
    if let IncomingReceipt::Answer(result) = classified {
        return Ok(SettledReceiptOutcome::Stop(result).into());
    }
    // Only a wake records its session hand-over, so only a wake's settlement is reported.
    let settled_wake = |outcome: SettledWakeOutcome| {
        kind.records_hand_over().then(|| WakeMailSettled {
            message_id: message.clone(),
            outcome,
            settled_at: now,
        })
    };
    let applied = |settled_wake: Option<WakeMailSettled>| AppliedReceipt {
        outcome: SettledReceiptOutcome::Applied {
            ready: None,
            retired_recipient: None,
        },
        settled_wake,
        held_wake_refusal: None,
        held_wake_not_known: None,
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
        return Ok(SettledReceiptOutcome::Stop(ReceiptResult::NoSuchMessage).into());
    };
    let settlement = stored.decode_settlement(kind)?;
    let (incoming, next_tag, refusal, seen_at) = match classified {
        IncomingReceipt::Settle {
            settlement,
            next_tag,
            refusal,
            seen_at,
        } => (settlement, next_tag, refusal, seen_at),
        IncomingReceipt::NotKnown => {
            return Ok(match settlement {
                SystemSettlement::Queued => {
                    SettledReceiptOutcome::Stop(ReceiptResult::NotApplicable).into()
                }
                SystemSettlement::Delivered => AppliedReceipt {
                    outcome: SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled),
                    settled_wake: None,
                    held_wake_refusal: None,
                    held_wake_not_known: Some(HeldWakeNotKnown {
                        message_id: message.clone(),
                        settled_at: now,
                    }),
                },
                SystemSettlement::Seen
                | SystemSettlement::Refused(_)
                | SystemSettlement::Cancelled => {
                    SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled).into()
                }
            });
        }
        IncomingReceipt::Answer(result) => return Ok(SettledReceiptOutcome::Stop(result).into()),
    };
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
        return Ok(applied(settled_wake(SettledWakeOutcome::Seen {
            completed_at,
        })));
    }
    // A wake the Router holds may still be refused for its session. The mail owner cannot
    // know whether a delivery still waits on that hand-off, so it names the refusal and writes
    // nothing; the composer that owns wake deliveries decides.
    if let (SystemSettlement::Delivered, SystemSettlement::Refused(reason), true) =
        (settlement, incoming, kind.records_hand_over())
    {
        return Ok(AppliedReceipt {
            outcome: SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled),
            settled_wake: None,
            held_wake_refusal: Some(HeldWakeRefusal {
                message_id: message.clone(),
                target: target.clone(),
                reason,
                refused_at: now,
            }),
            held_wake_not_known: None,
        });
    }
    if settlement != SystemSettlement::Queued {
        return Ok(SettledReceiptOutcome::Stop(if settlement == incoming {
            ReceiptResult::Recorded
        } else {
            ReceiptResult::AlreadySettled
        })
        .into());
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
        retire_system_projections(transaction, message, kind, now).await?;
        return Ok(AppliedReceipt {
            outcome: SettledReceiptOutcome::Stop(ReceiptResult::AlreadySettled),
            settled_wake: settled_wake(SettledWakeOutcome::Expired),
            held_wake_refusal: None,
            held_wake_not_known: None,
        });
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
    retire_system_projections(transaction, message, kind, now).await?;
    // System writers continue to rely on the post-event completion for publication.
    Ok(applied(match (seen_at, incoming) {
        (Some(completed_at), _) => settled_wake(SettledWakeOutcome::Seen { completed_at }),
        (None, SystemSettlement::Refused(reason)) => {
            settled_wake(SettledWakeOutcome::Refused(reason))
        }
        // Inbox custody is not the session's hand-over: the delivery stays in flight, but its
        // offer no longer waits on Central's window.
        (None, SystemSettlement::Delivered) => settled_wake(SettledWakeOutcome::Delivered),
        (None, SystemSettlement::Queued | SystemSettlement::Seen | SystemSettlement::Cancelled) => {
            None
        }
    }))
}

macro_rules! held_wake_refusal_query {
    ($emit:ident,$refusal:expr,$reason:expr) => {
        $emit!(
            "src/queries/apply_held_wake_refusal.sql",
            $reason,
            format_utc_millis($refusal.refused_at),
            $refusal.message_id.to_string(),
            $refusal.target.to_string()
        )
    };
}

/// Applies the Router's refusal of a wake message it already holds, once the composer found
/// the delivery whose hand-off waits on it: the message fails with that reason.
pub async fn refuse_held_wake<T: CentralTransaction>(
    transaction: &mut T,
    refusal: &HeldWakeRefusal,
) -> Result<SettledReceiptOutcome, DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    macro_rules! bind_held_refusal {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            query::<T::Database>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($arg))+
        };
    }
    let reason = enum_text(refusal.reason)?;
    let written = held_wake_refusal_query!(bind_held_refusal, refusal, reason)
        .execute(transaction.executor())
        .await?;
    require_one_affected_row::<T>(written)?;
    Ok(SettledReceiptOutcome::Applied {
        ready: None,
        retired_recipient: None,
    })
}

async fn retire_system_projections<T: CentralTransaction>(
    transaction: &mut T,
    message: &MessageId,
    kind: SystemReceiptKind,
    now: Timestamp,
) -> Result<(), DirectApplyFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    i64: Type<T::Database> + for<'q> Encode<'q, T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    if matches!(kind, SystemReceiptKind::Notice) {
        const DELETE_ITEMS: &str = include_str!("queries/delete_notice_items_for_message.sql");
        #[cfg(test)]
        let _ = sqlx::query_file!(
            "src/queries/delete_notice_items_for_message.sql",
            message.as_str()
        );
        query::<T::Database>(DELETE_ITEMS)
            .bind(message.to_string())
            .execute(transaction.executor())
            .await?;
    }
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
