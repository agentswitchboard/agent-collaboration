//! S4a wakes, deliveries, change events and operation receipts on the organization's lent
//! transaction. Every read decodes strictly; every update is guarded on the row exactly as it
//! was read, so a row that moved since affects nothing and fails the transaction.
use crate::s4a_delivery_store_rows::{DeliveryRecord, StoredRetiredDelivery, StoredWakeDelivery};
use crate::s4a_due_entries::{keep_delivery_due, keep_wake_due};
use crate::s4a_store_values::{encode_json, time};
use crate::s4a_wake_model::WakeCreator;
use crate::s4a_wake_store_rows::{StoredS4aWake, WakeRecord, state_tag};
use central_engine_model::EngineTime;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{stored_values::format_utc_millis, workspace_decode_error::corrupt};
use serde::Serialize;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, from_row::FromRow, query::query, query_as::query_as, row::Row, types::Type,
};
use workspace_ids::{CentralSessionId, ChangeId, SessionRef, WakeId};
use workspace_model::automation_timing::{DeliveryId, WakeState};
use workspace_model::s4a_wake_wire::{OperationId, WakeDeliveryView};

pub(crate) struct RetiredDeliveryRow {
    pub(crate) delivery_id: String,
    pub(crate) view: Result<WakeDeliveryView, StoreFailure>,
}

/// One recorded operation receipt as SQLite returns it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredReceipt {
    pub(crate) operation_id: String,
    pub(crate) caller_scope: String,
    pub(crate) operation_kind: String,
    pub(crate) request_fingerprint: String,
    pub(crate) reply_json: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredSessionRoute {
    pub(crate) central_session_id: String,
    pub(crate) current_machine_id: String,
    pub(crate) current_agent_session_id: String,
    pub(crate) session_state: String,
    pub(crate) enrollment_state: Option<String>,
    pub(crate) enrollment_ended_at: Option<String>,
}

/// What Central's mail store holds for one handed-off wake message: its kind, its state, the
/// Router's refusal and the session's completed hand-over, each as the mail owner wrote it.
#[derive(Clone, Debug, sqlx::FromRow)]
pub(crate) struct StoredMailEvidence {
    pub(crate) message_kind: String,
    pub(crate) state: String,
    pub(crate) failure_reason: Option<String>,
    pub(crate) seen_completed_at: Option<String>,
}

/// The rows a session caller may see: wakes it made, or wakes that target it.
pub(crate) struct WakeVisibility {
    pub(crate) creator_key: String,
    pub(crate) target: SessionRef,
    pub(crate) central_session_id: Option<CentralSessionId>,
}

/// One wake-list query: its keyset cursor, its filters and the caller's visibility.
pub(crate) struct WakeListQuery {
    pub(crate) after: Option<WakeId>,
    pub(crate) state: Option<&'static str>,
    pub(crate) target: Option<SessionRef>,
    pub(crate) target_central_session_id: Option<CentralSessionId>,
    pub(crate) visibility: Option<WakeVisibility>,
    pub(crate) fetch: i64,
}

/// The keyset cursor a first page starts from: every canonical UUIDv7 sorts above it, so the
/// list reads an index range from its first entry instead of testing each entry for a cursor.
const FIRST_PAGE: &str = "";

fn session_columns(session: Option<&SessionRef>) -> (Option<String>, Option<String>) {
    session.map_or((None, None), |session| {
        (
            Some(session.machine_id.as_str().to_owned()),
            Some(session.session_id.as_str().to_owned()),
        )
    })
}

/// One change event, written beside the change it records.
pub(crate) struct WakeEventRow<'event, Payload: Serialize> {
    pub(crate) event_id: &'event ChangeId,
    pub(crate) wake_id: &'event WakeId,
    pub(crate) kind: &'static str,
    pub(crate) payload: &'event Payload,
    pub(crate) at: EngineTime,
}

macro_rules! read_rows {
    ($row:ty, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!($row, $file $(, $input)*);
        query_as::<_, $row>(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($input))*
    }};
}

macro_rules! change_rows {
    ($tx:expr, $file:literal $(, $input:expr)* $(,)?) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!($file $(, $input)*);
        let result = query(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/", $file)))$(.bind($input))*
            .execute($tx.executor()).await.map_err(|_| StoreFailure::Unavailable)?;
        Transaction::rows_affected(result)
    }};
}

pub(crate) struct WakeRepository<'a, Transaction> {
    pub(crate) tx: &'a mut Transaction,
}

impl<Transaction: CentralTransaction> WakeRepository<'_, Transaction>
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
    pub(crate) async fn wake(
        &mut self,
        wake_id: &WakeId,
    ) -> Result<Option<WakeRecord>, StoreFailure> {
        read_rows!(
            StoredS4aWake,
            "src/queries/s4a_read_wake.sql",
            wake_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)?
        .map(StoredS4aWake::decode)
        .transpose()
    }

    /// The target session's active or paused S4a wake, if any.
    pub(crate) async fn slot_holder(
        &mut self,
        target_central_session_id: &CentralSessionId,
    ) -> Result<Option<WakeRecord>, StoreFailure> {
        let mut rows = read_rows!(
            StoredS4aWake,
            "src/queries/s4a_read_slot.sql",
            target_central_session_id.as_str().to_owned()
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?;
        if rows.len() > 1 {
            return Err(corrupt("automation_wakes.target"));
        }
        rows.pop().map(StoredS4aWake::decode).transpose()
    }

    pub(crate) async fn list(
        &mut self,
        list: WakeListQuery,
    ) -> Result<Vec<WakeRecord>, StoreFailure> {
        let (creator, (visible_machine, visible_session), visible_central) = match &list.visibility
        {
            Some(visibility) => (
                Some(visibility.creator_key.clone()),
                session_columns(Some(&visibility.target)),
                visibility
                    .central_session_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
            ),
            None => (None, (None, None), None),
        };
        let after = list
            .after
            .map_or_else(|| FIRST_PAGE.to_owned(), |after| after.as_str().to_owned());
        let state = list.state.map(str::to_owned);
        let (target_machine, target_session) = session_columns(list.target.as_ref());
        let target_central = list
            .target_central_session_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let fetch = list.fetch;
        read_rows!(
            StoredS4aWake,
            "src/queries/s4a_list_wakes.sql",
            after,
            state,
            target_machine,
            target_session,
            creator,
            visible_machine,
            visible_session,
            visible_central,
            target_central,
            fetch
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?
        .into_iter()
        .map(StoredS4aWake::decode)
        .collect()
    }

    pub(crate) async fn insert_wake(&mut self, record: &WakeRecord) -> Result<(), StoreFailure> {
        let columns = record.columns()?;
        let inserted = change_rows!(
            self.tx,
            "src/queries/s4a_insert_wake.sql",
            columns.wake_id,
            columns.target,
            columns.due_at,
            columns.text,
            columns.state,
            columns.created_at,
            columns.updated_at,
            columns.created_by,
            columns.delivery_mode,
            columns.generation_guard,
            columns.timing_rule,
            columns.expires_at,
            columns.next_due_at,
            columns.first_fire_json,
            columns.delivery_link_json,
            columns.finished_reason,
            columns.latest_change_id,
            columns.target_machine_id,
            columns.target_session_id,
            columns.created_by_key,
            columns.target_central_session_id
        );
        require_one(inserted)?;
        keep_wake_due(self.tx, None, &record.wake, record.updated_at).await
    }

    /// Writes `next` over the wake exactly as `prior` read it.
    pub(crate) async fn update_wake(
        &mut self,
        prior: &WakeRecord,
        next: &WakeRecord,
    ) -> Result<(), StoreFailure> {
        let columns = next.columns()?;
        let updated = change_rows!(
            self.tx,
            "src/queries/s4a_update_wake.sql",
            columns.state,
            columns.next_due_at,
            columns.first_fire_json,
            columns.delivery_link_json,
            columns.finished_reason,
            columns.latest_change_id,
            columns.updated_at,
            columns.wake_id,
            prior.latest_change_id.as_str().to_owned()
        );
        require_one(updated)?;
        keep_wake_due(self.tx, Some(&prior.wake), &next.wake, next.updated_at).await
    }

    pub(crate) async fn delivery(
        &mut self,
        delivery_id: &DeliveryId,
    ) -> Result<Option<StoredWakeDelivery>, StoreFailure> {
        read_rows!(
            StoredWakeDelivery,
            "src/queries/s4a_read_delivery.sql",
            delivery_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }

    pub(crate) async fn deliveries(
        &mut self,
        wake_id: &WakeId,
        creator: &WakeCreator,
        after: Option<&DeliveryId>,
        fetch: i64,
    ) -> Result<Vec<DeliveryRecord>, StoreFailure> {
        let after = after.map_or_else(|| FIRST_PAGE.to_owned(), |after| after.as_str().to_owned());
        read_rows!(
            StoredWakeDelivery,
            "src/queries/s4a_list_deliveries.sql",
            wake_id.as_str().to_owned(),
            after,
            fetch
        )
        .fetch_all(self.tx.executor())
        .await
        .map_err(read_failure)?
        .into_iter()
        .map(|row| row.decode(creator))
        .collect()
    }

    pub(crate) async fn retired_deliveries(
        &mut self,
        after: &str,
        fetch: i64,
    ) -> Result<Vec<RetiredDeliveryRow>, StoreFailure> {
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file_as!(
            StoredRetiredDelivery,
            "src/queries/s4a_list_retired_deliveries.sql",
            after.to_owned(),
            fetch
        );
        query::<Transaction::Database>(include_str!("queries/s4a_list_retired_deliveries.sql"))
            .bind(after.to_owned())
            .bind(fetch)
            .try_map(|row| {
                let delivery_id = row.try_get("delivery_id")?;
                let view = match StoredRetiredDelivery::from_row(&row) {
                    Ok(stored) => stored.view(),
                    Err(error @ sqlx_core::Error::ColumnDecode { .. }) => Err(read_failure(error)),
                    Err(error) => return Err(error),
                };
                Ok(RetiredDeliveryRow { delivery_id, view })
            })
            .fetch_all(self.tx.executor())
            .await
            .map_err(read_failure)
    }

    pub(crate) async fn insert_delivery(
        &mut self,
        record: &DeliveryRecord,
    ) -> Result<(), StoreFailure> {
        let columns = record.columns()?;
        let inserted = change_rows!(
            self.tx,
            "src/queries/s4a_insert_delivery.sql",
            columns.delivery_id,
            columns.wake_id,
            columns.occurrence_id,
            columns.mail_message_id,
            columns.covered_through_at,
            columns.state,
            columns.attempt_count,
            columns.next_retry_at,
            columns.state_json,
            columns.handoff_json,
            columns.created_at,
            columns.updated_at
        );
        require_one(inserted)?;
        let window = self.offer_due(&record.delivery).await?;
        keep_delivery_due(self.tx, None, &record.delivery, window, record.updated_at).await
    }

    /// Writes `next` over the delivery exactly as `prior` read it.
    pub(crate) async fn update_delivery(
        &mut self,
        prior: &DeliveryRecord,
        next: &DeliveryRecord,
    ) -> Result<(), StoreFailure> {
        let before = prior.columns()?;
        let columns = next.columns()?;
        let prior_due = self.delivery_due_now(&prior.delivery).await?;
        let updated = change_rows!(
            self.tx,
            "src/queries/s4a_update_delivery.sql",
            columns.state,
            columns.attempt_count,
            columns.next_retry_at,
            columns.state_json,
            columns.covered_through_at,
            columns.updated_at,
            columns.delivery_id,
            before.state_json,
            before.updated_at
        );
        require_one(updated)?;
        let window = self.offer_due(&next.delivery).await?;
        keep_delivery_due(
            self.tx,
            Some(prior_due),
            &next.delivery,
            window,
            next.updated_at,
        )
        .await
    }

    pub(crate) async fn record_event<Payload: Serialize>(
        &mut self,
        event: WakeEventRow<'_, Payload>,
    ) -> Result<(), StoreFailure> {
        let inserted = change_rows!(
            self.tx,
            "src/queries/s4a_insert_event.sql",
            event.event_id.as_str().to_owned(),
            event.wake_id.as_str().to_owned(),
            event.kind.to_owned(),
            encode_json(event.payload, "automation_events.payload_json")?,
            format_utc_millis(event.at)
        );
        require_one(inserted)
    }

    pub(crate) async fn receipt(
        &mut self,
        operation_id: &OperationId,
    ) -> Result<Option<StoredReceipt>, StoreFailure> {
        read_rows!(
            StoredReceipt,
            "src/queries/s4a_read_receipt.sql",
            operation_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }

    pub(crate) async fn insert_receipt(
        &mut self,
        receipt: &StoredReceipt,
    ) -> Result<(), StoreFailure> {
        let inserted = change_rows!(
            self.tx,
            "src/queries/s4a_insert_receipt.sql",
            receipt.operation_id.clone(),
            receipt.caller_scope.clone(),
            receipt.operation_kind.clone(),
            receipt.request_fingerprint.clone(),
            receipt.reply_json.clone(),
            receipt.created_at.clone()
        );
        require_one(inserted)
    }

    /// The live session route at `target`, when it is currently attached there.
    pub(crate) async fn live_session_route(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<StoredSessionRoute>, StoreFailure> {
        read_rows!(
            StoredSessionRoute,
            "src/queries/s4a_read_live_session.sql",
            target.machine_id.as_str().to_owned(),
            target.session_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }

    /// The stored session route for `central_session_id`, whether live, detached, or ended.
    pub(crate) async fn session_route(
        &mut self,
        central_session_id: &CentralSessionId,
    ) -> Result<Option<StoredSessionRoute>, StoreFailure> {
        read_rows!(
            StoredSessionRoute,
            "src/queries/s4a_read_session_route.sql",
            central_session_id.as_str().to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }

    /// The live session at `target`, as its central session id, when it is registered and attached.
    pub(crate) async fn live_session(
        &mut self,
        target: &SessionRef,
    ) -> Result<Option<CentralSessionId>, StoreFailure> {
        let Some(route) = self.live_session_route(target).await? else {
            return Ok(None);
        };
        if route.session_state != "active"
            || route.enrollment_state.as_deref() != Some("enrolled")
            || route.enrollment_ended_at.is_some()
        {
            return Ok(None);
        }
        route
            .central_session_id
            .parse()
            .map(Some)
            .map_err(|_| corrupt("actor_machine_sessions.central_session_id"))
    }

    pub(crate) async fn mail_evidence(
        &mut self,
        message_id: &str,
    ) -> Result<Option<StoredMailEvidence>, StoreFailure> {
        read_rows!(
            StoredMailEvidence,
            "src/queries/s4a_read_mail_evidence.sql",
            message_id.to_owned()
        )
        .fetch_optional(self.tx.executor())
        .await
        .map_err(read_failure)
    }
}

/// The stored state filter value for a wake state.
pub(crate) fn stored_state(state: WakeState) -> &'static str {
    state_tag(state)
}

/// A stored time the evidence names; corrupt when unreadable.
pub(crate) fn evidence_time(stored: &str, column: &str) -> Result<EngineTime, StoreFailure> {
    time(stored, column)
}

/// A read the store could not hand back as the row's declared types is a damaged row, charged to
/// its own subject; any other read failure is the store being unavailable.
pub(crate) fn read_failure(error: sqlx_core::Error) -> StoreFailure {
    match error {
        sqlx_core::Error::ColumnDecode { index, .. } => corrupt(&format!("s4a row {index}")),
        sqlx_core::Error::ColumnNotFound(column) => corrupt(&format!("s4a row {column}")),
        sqlx_core::Error::Decode(_) | sqlx_core::Error::TypeNotFound { .. } => {
            corrupt("s4a row value")
        }
        _ => StoreFailure::Unavailable,
    }
}

fn require_one(rows: u64) -> Result<(), StoreFailure> {
    if rows == 1 {
        Ok(())
    } else {
        Err(StoreFailure::Unavailable)
    }
}

#[path = "s4a_wake_repository_engine.rs"]
mod engine_rows;
pub(crate) use engine_rows::OfferWindow;
