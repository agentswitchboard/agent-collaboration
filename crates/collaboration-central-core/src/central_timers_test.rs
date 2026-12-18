//! Cold recovery dispatches a mixed list on the real Central schema. The two
//! host suites separately cover boot, alarm publication and source discovery.
use super::*;
use crate::mcp_control_plane::SqliteCentral;
use central_engine_test_support::{
    reach::ReachTracker,
    sqlite::{database, key, wake},
    timer::{target, time},
};
use central_storage::{BatchOutcome, CorruptReason, SqlValue, Statement, StoreCall, StoreReply};
use fleet_engine::{CheckedDueFailure, FailureRecord};
use fleet_lent_transaction::CentralTransaction;
use fleet_mail::{
    AdmittedDirectSend, AppliedDirectStatus, ApplyMark, ApplyReceiptBatch, DirectMark,
    DirectMessageStore, DirectOffer, DirectOfferLookup, DirectReadFailure, DirectSendLookup,
    DirectSendResult, DirectWriteFailure, OfferPageLookup, OwnedDirectStatus, RejectedDirectMark,
    RestoredMailReceiptBatch, RetainedDirectSendRead,
};
use fleet_runtime::{ClockIds, FleetRuntime};
use fleet_runtime_ports::{Clock, IdSource, SyncTime};
use fleet_signin::{
    organization_authority::StoredStampRead,
    stamp_store::{StampStore, StampWrite},
};
use futures_util::future::BoxFuture;
use hegel::generators as gs;
use sqlx::{Sqlite, SqliteConnection};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakeInput {
    Healthy,
    BadOccurrence,
    MissingKey,
}

#[test]
fn hegel_cold_recovery_fires_and_charges_only_the_named_wakes() {
    use WakeInput::{BadOccurrence, Healthy, MissingKey};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(&[
        "cases",
        "empty",
        "ten",
        "fired",
        "charged",
        "skipped",
        "healthy after damage",
    ]);
    hegel::Hegel::new(|case: hegel::TestCase| {
        let length = case.draw(gs::integers::<usize>().max_value(10));
        let inputs = case.draw(
            gs::vecs(gs::sampled_from(vec![Healthy, BadOccurrence, MissingKey]))
                .min_size(length)
                .max_size(length),
        );
        runtime.block_on(check_dispatch(&inputs));
        reach.mark("cases");
        if inputs.is_empty() {
            reach.mark("empty");
        }
        if inputs.len() == 10 {
            reach.mark("ten");
        }
        let mut damaged = false;
        for input in inputs {
            match input {
                Healthy => {
                    reach.mark("fired");
                    if damaged {
                        reach.mark("healthy after damage");
                    }
                }
                BadOccurrence => {
                    reach.mark("charged");
                    damaged = true;
                }
                MissingKey => {
                    reach.mark("skipped");
                    damaged = true;
                }
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(100).seed(Some(167)))
    .run();
    eprintln!("generated cold recovery: {reach:?}");
    reach.assert_all_reached();
}

#[tokio::test]
async fn cold_recovery_handles_empty_and_full_mixed_lists() {
    use WakeInput::{BadOccurrence, Healthy, MissingKey};
    check_dispatch(&[]).await;
    check_dispatch(&[Healthy]).await;
    check_dispatch(&[
        MissingKey,
        BadOccurrence,
        Healthy,
        BadOccurrence,
        Healthy,
        MissingKey,
        Healthy,
        MissingKey,
        BadOccurrence,
        Healthy,
    ])
    .await;
}

async fn check_dispatch(inputs: &[WakeInput]) {
    let mut connection =
        database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    let mut expected_wakes = Vec::new();
    let mut expected_mail = Vec::new();
    let mut expected_attempts = Vec::new();
    let recipient = target();
    sqlx::query("INSERT INTO login_machines(machine_id,label,state,enrollment_generation,created_at,updated_at)
        VALUES (?,'Machine','enrolled',1,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')")
        .bind(recipient.machine_id.as_str()).execute(&mut connection).await.unwrap();
    let target = serde_json::to_string(&recipient).unwrap();
    for (index, input) in inputs.iter().enumerate() {
        let serial = u32::try_from(index).unwrap() + 10;
        let wake_id = key(serial);
        let occurrence = match input {
            WakeInput::MissingKey => continue,
            WakeInput::Healthy => {
                expected_wakes.push(vec![
                    SqlValue::Text(wake_id.clone()),
                    SqlValue::Text("done".into()),
                ]);
                expected_mail.push(vec![SqlValue::Text(wake_id.clone())]);
                300_000_i64
            }
            WakeInput::BadOccurrence => {
                expected_wakes.push(vec![
                    SqlValue::Text(wake_id.clone()),
                    SqlValue::Text("active".into()),
                ]);
                expected_attempts.push(vec![
                    SqlValue::Text("wake_timer".into()),
                    SqlValue::Text(wake_id.clone()),
                    SqlValue::Text("failing".into()),
                    SqlValue::Integer(1_i64.try_into().unwrap()),
                ]);
                9_223_372_036_855_i64
            }
        };
        wake(
            &mut connection,
            serial,
            "active",
            "1970-01-01T00:05:00.000Z",
        )
        .await;
        sqlx::query("UPDATE automation_wakes SET target=? WHERE wake_id=?")
            .bind(&target)
            .bind(&wake_id)
            .execute(&mut connection)
            .await
            .unwrap();
        sqlx::query("INSERT INTO engine_due_entries (due_entry_id,work_kind,entry_role,subject_key,
            occurrence_ms,base_due_ms,effective_due_ms,created_at,updated_at)
            VALUES (?,'wake_timer','item',?,?,300000,300000,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')")
            .bind(key(serial+100)).bind(wake_id).bind(occurrence).execute(&mut connection).await.unwrap();
    }

    let now = time(9);
    let query = central_engine_model::due_list_query(
        DueListKind::Wakes,
        now,
        DueBatchPolicy::DEFAULT.per_kind_cap,
    )
    .unwrap();
    let mut entries = fleet_engine::read_timed_due_entries(&mut Lent(&mut connection), query)
        .await
        .unwrap();
    // The indexed query excludes non-text keys. Exercise the dispatcher's
    // defensive branch at the generated positions between real decoded rows.
    for (index, input) in inputs.iter().enumerate() {
        if *input == WakeInput::MissingKey {
            entries.insert(
                index,
                DueEntry::UnreadableSubject {
                    reason: CorruptReason::BadValue {
                        column: "subject_key".into(),
                    },
                },
            );
        }
    }
    assert_eq!(entries.len(), inputs.len());

    let store = Arc::new(SqliteCentral::from_connection(connection));
    let clock = HeldTime(SyncTime::from_unix_millis(now.timestamp_millis()));
    let execution = FleetRuntime::open(
        key(1).try_into().unwrap(),
        store.clone(),
        OutsideWakeDispatch,
        Arc::new(clock),
        Arc::new(ClockIds::new(clock)),
        Default::default(),
        Arc::new(|_| {}),
    );
    let runtime = WorkspaceRuntime::new(
        execution,
        Arc::new(OutsideWakeDispatch),
        Arc::new(OutsideWakeDispatch),
    );
    runtime
        .dispatch_overdue_wake_entries(&FleetEngine::new(&runtime), now, entries)
        .await;

    assert_eq!(
        rows(
            &store,
            "SELECT wake_id,state FROM automation_wakes ORDER BY wake_id"
        )
        .await,
        expected_wakes
    );
    assert_eq!(rows(&store, "SELECT json_extract(body,'$.wakeId') FROM mail_messages WHERE message_kind='wake' ORDER BY 1").await, expected_mail);
    // Compare the entire table so a source charge or an invented key also fails.
    assert_eq!(rows(&store, "SELECT machine_kind,subject_key,state,failure_count FROM engine_work_attempts ORDER BY subject_key").await, expected_attempts);
}

async fn rows(store: &SqliteCentral, sql: &'static str) -> Vec<Vec<SqlValue>> {
    store
        .read(Statement { sql, args: vec![] })
        .await
        .unwrap()
        .rows
}

struct Lent<'a>(&'a mut SqliteConnection);

impl CentralTransaction for Lent<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }
    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct HeldTime(pub(crate) SyncTime);
impl Clock for HeldTime {
    fn now(&self) -> SyncTime {
        self.0
    }
}

// These required runtime ports have no role in a wake transition. Any call
// would mean the test no longer exercises the whole operation in SQLite.
#[derive(Clone)]
pub(crate) struct OutsideWakeDispatch;
impl WorkspaceStores for OutsideWakeDispatch {
    async fn call_workspace(
        &self,
        _: &workspace_ids::WorkspaceId,
        _: StoreCall,
    ) -> Result<StoreReply, StoreFailure> {
        panic!("unexpected workspace call")
    }
}

macro_rules! forbidden_call {
    ($name:ident($($arg:ty),* $(,)?) -> $result:ty) => {
        fn $name(&self, $(_: $arg),*) -> BoxFuture<'_, $result> {
            panic!("unexpected call to {}", stringify!($name))
        }
    };
}

impl StampStore for OutsideWakeDispatch {
    forbidden_call!(read_stamp() -> Result<StoredStampRead, StoreFailure>);
    forbidden_call!(write_stamp(StampWrite) -> Result<BatchOutcome, StoreFailure>);
}

impl DirectMessageStore for OutsideWakeDispatch {
    forbidden_call!(read_retained_send(DirectSendLookup) -> Result<RetainedDirectSendRead, DirectReadFailure>);
    forbidden_call!(apply_direct_send(AdmittedDirectSend) -> Result<DirectSendResult, DirectWriteFailure>);
    forbidden_call!(
        apply_receipt_batch(
            RestoredMailReceiptBatch,
            Arc<dyn IdSource>,
        ) -> Result<ApplyReceiptBatch, DirectWriteFailure>
    );
    forbidden_call!(apply_mark(DirectMark) -> Result<ApplyMark, CheckedDueFailure>);
    forbidden_call!(
        charge_rejected_mark(
            Box<RejectedDirectMark>,
            EngineTime,
        ) -> Result<Option<FailureRecord>, CheckedDueFailure>
    );
    forbidden_call!(settle_and_read_status(OwnedDirectStatus) -> Result<AppliedDirectStatus, DirectWriteFailure>);
    forbidden_call!(read_offer_page(OfferPageLookup) -> Result<fleet_mail::OfferPageRead, DirectReadFailure>);
    forbidden_call!(read_offer(DirectOfferLookup) -> Result<Option<DirectOffer>, DirectReadFailure>);
}
