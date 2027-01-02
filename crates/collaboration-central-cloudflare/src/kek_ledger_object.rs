//! Separate-restore-domain KEK ledger Durable Object (`KekLedgerObject`,
//! binding `KEK_LEDGER`, singleton name `"global"`) and `WorkerFleetRegistry`
//! client (Track 1 v5 §4.6).

#[cfg(feature = "test-support")]
#[path = "kek_ledger_migration_cases.rs"]
mod migration_cases;

#[path = "kek_ledger_roster.rs"]
pub(crate) mod roster;
use crate::statement_store::{self, AlarmPolicy};
use crate::worker_clock::WorkspaceClock;
use central_link_protocol::organization_roster_rpc::ORGANIZATION_ROSTER_ROUTE;
use central_storage::{BatchOutcome, ReadOutcome, Statement, StatementBatch, StoreFailure};
use collaboration_central_core::kek_ledger::{
    KekLedgerError, KekLedgerPort, KekLedgerStore, KekReservation, SerializedStoreTx,
    SerializedTransactionStore, SerializedTxWork, StatementStore,
};
use collaboration_central_core::ticket_key_envelope::{KekDocument, KekDocumentError};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime::ClockIds;
use futures_util::lock::Mutex;
use roster::{OrganizationRequest, RegistryReader};
use serde::{Deserialize, Serialize};
use sqlx_durable_object::{DoConnection, DoTransaction};
use std::cell::{Cell, OnceCell};
use std::future::Future;
use std::ops::ControlFlow;
use std::sync::Arc;
use worker::send::{SendFuture, SendWrapper};
use worker::{
    DurableObject, Env, Headers, Method, Request, RequestInit, Response, Result, State,
    durable_object, js_sys, wasm_bindgen,
};
use zeroize::Zeroizing;

pub(crate) use crate::central_entry_header::{
    KEK_LEDGER_BINDING, KEK_LEDGER_GLOBAL_NAME, KEK_LEDGER_TARGET_HEADER,
};
pub(crate) const TICKET_KEY_WRAP_KEKS_SECRET: &str = "TICKET_KEY_WRAP_KEKS";

/// Adapts a Durable Object `DoConnection` (with optional serialized write gate)
/// to `StatementStore` and `SerializedTransactionStore`.
pub(crate) struct DoStatementStore<'a> {
    connection: &'a DoConnection,
    tx_gate: Option<&'a Mutex<()>>,
}

impl<'a> DoStatementStore<'a> {
    pub(crate) const fn new(connection: &'a DoConnection) -> Self {
        Self {
            connection,
            tx_gate: None,
        }
    }

    const fn with_gate(connection: &'a DoConnection, tx_gate: &'a Mutex<()>) -> Self {
        Self {
            connection,
            tx_gate: Some(tx_gate),
        }
    }
}

/// One successful floor sync covers all custody paths on this org object,
/// including the runtime's separately opened connection (Track 1 v5 §4.6).
pub(crate) struct OrgKekFloorSyncGate {
    synced: Mutex<bool>,
    custody_tx_gate: Arc<Mutex<()>>,
    env: Arc<SendWrapper<Env>>,
    clock: WorkspaceClock,
    link_ids: Arc<ClockIds<WorkspaceClock>>,
}

impl OrgKekFloorSyncGate {
    pub(crate) fn new(
        custody_tx_gate: Arc<Mutex<()>>,
        env: Arc<SendWrapper<Env>>,
        clock: WorkspaceClock,
        link_ids: Arc<ClockIds<WorkspaceClock>>,
    ) -> Self {
        Self {
            synced: Mutex::new(false),
            custody_tx_gate,
            env,
            clock,
            link_ids,
        }
    }

    // Only preflight may use this before sync. run_serialized releases the
    // transaction gate before the caller enters ensure_synced.
    pub(crate) fn raw_gated_store<'a>(
        &'a self,
        connection: &'a DoConnection,
    ) -> DoStatementStore<'a> {
        DoStatementStore::with_gate(connection, &self.custody_tx_gate)
    }

    pub(crate) async fn ensure_synced(
        &self,
        connection: &DoConnection,
        organization: &OrganizationId,
    ) -> std::result::Result<(), StoreFailure> {
        // Take this lock before the batch's transaction gate, never inside a transaction.
        let mut synced = self.synced.lock().await;
        if !*synced {
            let store = self.raw_gated_store(connection);
            let ledger = WorkerFleetRegistry::new((**self.env).clone());
            collaboration_central_core::org_kek_fence::sync_org_floor_from_ledger(
                &store,
                &ledger,
                organization,
                &self.clock,
                &*self.link_ids,
            )
            .await
            .map_err(|_| StoreFailure::Unavailable)?;
            *synced = true;
        }
        Ok(())
    }

    pub(crate) async fn synced_store<'a>(
        &'a self,
        connection: &'a DoConnection,
        organization: &OrganizationId,
    ) -> std::result::Result<DoStatementStore<'a>, StoreFailure> {
        self.ensure_synced(connection, organization).await?;
        Ok(self.raw_gated_store(connection))
    }
}

enum DoTxStop<Rejected> {
    Rejected(Rejected),
    Failed(StoreFailure),
}

impl<Rejected> From<sqlx_core::Error> for DoTxStop<Rejected> {
    fn from(_: sqlx_core::Error) -> Self {
        Self::Failed(StoreFailure::Unavailable)
    }
}

struct DoSerializedTx(SendWrapper<DoTransaction>);

impl SerializedStoreTx for DoSerializedTx {
    fn read(
        &mut self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send {
        let tx = &*self.0;
        let owned = statement.into();
        SendFuture::new(async move {
            let rows = statement_store::bound(&owned)
                .fetch_all(tx)
                .await
                .map_err(|_| StoreFailure::Unavailable)?;
            statement_store::read_outcome(&rows)
        })
    }

    fn execute(
        &mut self,
        statement: Statement,
    ) -> impl Future<Output = Result<u64, StoreFailure>> + Send {
        let tx = &*self.0;
        let owned = statement.into();
        SendFuture::new(async move {
            let result = statement_store::bound(&owned)
                .execute(tx)
                .await
                .map_err(|_| StoreFailure::Unavailable)?;
            Ok(result.rows_affected())
        })
    }
}

impl StatementStore for DoStatementStore<'_> {
    fn run_batch(
        &self,
        batch: StatementBatch,
    ) -> impl Future<Output = Result<BatchOutcome, StoreFailure>> + Send {
        let connection = self.connection;
        let tx_gate = self.tx_gate;
        SendFuture::new(async move {
            let _guard = match tx_gate {
                Some(gate) => Some(gate.lock().await),
                None => None,
            };
            statement_store::run_batch(connection, batch.into(), AlarmPolicy::Ignore).await
        })
    }

    fn read(
        &self,
        statement: Statement,
    ) -> impl Future<Output = Result<ReadOutcome, StoreFailure>> + Send {
        let connection = self.connection;
        SendFuture::new(async move { statement_store::read(connection, statement.into()).await })
    }
}

impl SerializedTransactionStore for DoStatementStore<'_> {
    fn run_serialized<Applied, Rejected, Work>(
        &self,
        work: Work,
    ) -> impl Future<Output = Result<ControlFlow<Rejected, Applied>, StoreFailure>> + Send
    where
        Applied: Send + 'static,
        Rejected: Send + 'static,
        Work: SerializedTxWork<Applied, Rejected>,
    {
        let connection = self.connection;
        let tx_gate = self.tx_gate;
        SendFuture::new(async move {
            let _guard = match tx_gate {
                Some(gate) => Some(gate.lock().await),
                None => None,
            };
            let outcome = connection
                .transaction(move |transaction| async move {
                    let mut tx = DoSerializedTx(SendWrapper::new(transaction));
                    match work.run(&mut tx).await {
                        Ok(ControlFlow::Continue(applied)) => Ok(applied),
                        Ok(ControlFlow::Break(rejected)) => Err(DoTxStop::Rejected(rejected)),
                        Err(failure) => Err(DoTxStop::Failed(failure)),
                    }
                })
                .await;
            match outcome {
                Ok(applied) => Ok(ControlFlow::Continue(applied)),
                Err(DoTxStop::Rejected(rejected)) => Ok(ControlFlow::Break(rejected)),
                Err(DoTxStop::Failed(failure)) => Err(failure),
            }
        })
    }
}

/// Loads and validates `TICKET_KEY_WRAP_KEKS` from Worker `Env`, failing closed
/// if missing or malformed (Track 1 §4.6).
pub(crate) fn load_kek_document_from_env(
    env: &Env,
) -> std::result::Result<KekDocument, KekDocumentError> {
    let raw = env
        .secret(TICKET_KEY_WRAP_KEKS_SECRET)
        .map(|secret| Zeroizing::new(secret.to_string()))
        .map_err(|_| KekDocumentError::EmptyDocument)?;
    KekDocument::parse_json(&raw)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReserveRequest {
    write_generation: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerationRequest {
    generation: u32,
}

#[cfg(feature = "test-support")]
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SeedCountRequest {
    generation: u32,
    count: u64,
}

#[cfg(feature = "test-support")]
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SetClockRequest {
    unix_millis: i64,
}

#[durable_object]
pub struct KekLedgerObject {
    state: State,
    env: Env,
    connection: OnceCell<RegistryReader>,
    migrated: Cell<bool>,
    #[cfg(feature = "test-support")]
    unavailable: Cell<bool>,
    #[cfg(feature = "test-support")]
    ledger_unavailable: Cell<bool>,
    #[cfg(feature = "test-support")]
    refused_calls: Cell<u32>,
    clock: WorkspaceClock,
    ids: ClockIds<WorkspaceClock>,
}

impl KekLedgerObject {
    fn check_global_target(&self, request: &Request) -> Result<()> {
        let header = request
            .headers()
            .get(KEK_LEDGER_TARGET_HEADER)?
            .ok_or_else(|| worker::Error::RustError("KEK ledger target header missing".into()))?;
        if header != KEK_LEDGER_GLOBAL_NAME {
            return Err(worker::Error::RustError(
                "KEK ledger target must be global".into(),
            ));
        }
        if self
            .env
            .durable_object(KEK_LEDGER_BINDING)?
            .id_from_name(KEK_LEDGER_GLOBAL_NAME)?
            .to_string()
            != self.state.id().to_string()
        {
            return Err(worker::Error::RustError(
                "KEK ledger physical id mismatch".into(),
            ));
        }
        Ok(())
    }

    async fn open_store(&self) -> std::result::Result<&RegistryReader, StoreFailure> {
        let connection = self.connection.get_or_init(|| RegistryReader {
            connection: DoConnection::new(self.state.storage()),
            clock: self.clock.clone(),
        });
        if !self.migrated.get() {
            statement_store::migrate(
                &connection.connection,
                crate::object_migrations::kek_ledger_store(),
            )
            .await
            .map_err(|failure| {
                worker::console_warn!("KEK ledger migration failed: {failure}");
                StoreFailure::Unavailable
            })?;
            self.migrated.set(true);
        }
        Ok(connection)
    }
}
impl DurableObject for KekLedgerObject {
    fn new(state: State, env: Env) -> Self {
        crate::worker_tracing::install();
        let clock = WorkspaceClock::default();
        let ids = ClockIds::new(clock.clone());
        Self {
            state,
            env,
            connection: OnceCell::new(),
            migrated: Cell::new(false),
            #[cfg(feature = "test-support")]
            unavailable: Cell::new(false),
            #[cfg(feature = "test-support")]
            ledger_unavailable: Cell::new(false),
            #[cfg(feature = "test-support")]
            refused_calls: Cell::new(0),
            clock,
            ids,
        }
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        if request.path() == ORGANIZATION_ROSTER_ROUTE {
            return self.handle_organization_roster(request).await;
        }
        self.check_global_target(&request)?;
        if request.method() != Method::Post {
            return Response::error("expected POST", 405);
        }
        let path = request.path();

        #[cfg(feature = "test-support")]
        if path == "/test/set-clock" {
            let body: SetClockRequest = request.json().await?;
            self.clock.hold(body.unix_millis);
            return Response::from_json(&true);
        }

        #[cfg(feature = "test-support")]
        if path == "/test/set-unavailable" {
            self.unavailable.set(request.json::<bool>().await?);
            return Response::from_json(&true);
        }
        #[cfg(feature = "test-support")]
        if path == "/test/set-ledger-unavailable" {
            self.ledger_unavailable.set(request.json::<bool>().await?);
            return Response::from_json(&true);
        }
        #[cfg(feature = "test-support")]
        if path == "/test/refused-calls" {
            return Response::from_json(&self.refused_calls.get());
        }
        #[cfg(feature = "test-support")]
        if self.unavailable.get()
            || (self.ledger_unavailable.get()
                && matches!(
                    path.as_str(),
                    "/write-floor" | "/reserve" | "/raise-write-floor" | "/reservations-committed"
                ))
        {
            self.refused_calls
                .set(self.refused_calls.get().saturating_add(1));
            return Response::error("kek ledger test unavailable", 503);
        }

        #[cfg(feature = "test-support")]
        if path == "/test/seed-ledger-v1" {
            return self.seed_ledger_v1().await;
        }
        #[cfg(feature = "test-support")]
        if path == "/test/open-ledger-v1" {
            return self.open_ledger_v1().await;
        }

        let connection = match self.open_store().await {
            Ok(conn) => conn,
            Err(failure) => {
                return Response::from_json(&Err::<(), KekLedgerError>(KekLedgerError::Store {
                    failure,
                }));
            }
        };
        let store = DoStatementStore::new(&connection.connection);
        let ops = KekLedgerStore::new(&store, &self.clock, &self.ids);

        match path.as_str() {
            "/record-provisioned-organization" | "/organization-exists" => {
                let body: OrganizationRequest = request.json().await?;
                self.roster_operation(&store, body, &path).await
            }
            #[cfg(feature = "test-support")]
            "/test/delete-roster-organization" => {
                let body: OrganizationRequest = request.json().await?;
                roster::delete_for_test(&store, body).await
            }
            "/reserve" => {
                let body: ReserveRequest = request.json().await?;
                let result = ops.reserve(body.write_generation).await;
                Response::from_json(&result)
            }
            "/raise-write-floor" => {
                let body: GenerationRequest = request.json().await?;
                let result = ops.raise_write_floor(body.generation).await;
                Response::from_json(&result)
            }
            "/write-floor" => {
                let result = ops.write_floor().await;
                Response::from_json(&result)
            }
            "/reservations-committed" => {
                let body: GenerationRequest = request.json().await?;
                let result = ops.reservations_committed(body.generation).await;
                Response::from_json(&result)
            }
            #[cfg(feature = "test-support")]
            "/test/seed-reservation-count" => {
                use collaboration_central_core::kek_ledger::KekLedgerTestSupport as _;
                let body: SeedCountRequest = request.json().await?;
                let result = ops
                    .seed_reservation_count(body.generation, body.count)
                    .await;
                Response::from_json(&result)
            }
            #[cfg(feature = "test-support")]
            "/test/migrations" => Self::ledger_history(&store).await,
            _ => Response::error("unknown KEK ledger route", 404),
        }
    }
}

/// Client handle from a Worker or `CentralObject` to the singleton `KEK_LEDGER/global` DO.
#[derive(Clone)]
pub(crate) struct WorkerFleetRegistry {
    env: Arc<SendWrapper<Env>>,
}

impl WorkerFleetRegistry {
    #[must_use]
    pub(crate) fn new(env: Env) -> Self {
        Self {
            env: Arc::new(SendWrapper::new(env)),
        }
    }

    async fn call_json<Req: Serialize, Resp: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &Req,
    ) -> std::result::Result<Resp, KekLedgerError> {
        let payload = serde_json::to_vec(body).map_err(|_| KekLedgerError::Store {
            failure: StoreFailure::Unavailable,
        })?;
        let headers = Headers::new();
        headers
            .set(KEK_LEDGER_TARGET_HEADER, KEK_LEDGER_GLOBAL_NAME)
            .map_err(|_| KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            })?;
        headers
            .set("content-type", "application/json")
            .map_err(|_| KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            })?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(js_sys::Uint8Array::from(payload.as_slice()).into()));
        let request = Request::new_with_init(&format!("https://kek-ledger.internal{path}"), &init)
            .map_err(|_| KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            })?;
        let namespace =
            self.env
                .durable_object(KEK_LEDGER_BINDING)
                .map_err(|_| KekLedgerError::Store {
                    failure: StoreFailure::Unavailable,
                })?;
        let stub = namespace
            .id_from_name(KEK_LEDGER_GLOBAL_NAME)
            .and_then(|id| id.get_stub())
            .map_err(|_| KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            })?;
        let mut response =
            stub.fetch_with_request(request)
                .await
                .map_err(|_| KekLedgerError::Store {
                    failure: StoreFailure::Unavailable,
                })?;
        if response.status_code() != 200 {
            crate::cloudflare_transport::finish_unwanted_response(response).await;
            return Err(KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            });
        }
        response
            .json::<std::result::Result<Resp, KekLedgerError>>()
            .await
            .map_err(|_| KekLedgerError::Store {
                failure: StoreFailure::Unavailable,
            })?
    }
}

impl KekLedgerPort for WorkerFleetRegistry {
    fn reserve(
        &self,
        write_generation: u32,
    ) -> impl Future<Output = std::result::Result<KekReservation, KekLedgerError>> + Send {
        let this = self.clone();
        SendFuture::new(async move {
            this.call_json("/reserve", &ReserveRequest { write_generation })
                .await
        })
    }

    fn raise_write_floor(
        &self,
        generation: u32,
    ) -> impl Future<Output = std::result::Result<u32, KekLedgerError>> + Send {
        let this = self.clone();
        SendFuture::new(async move {
            this.call_json("/raise-write-floor", &GenerationRequest { generation })
                .await
        })
    }

    fn write_floor(&self) -> impl Future<Output = std::result::Result<u32, KekLedgerError>> + Send {
        let this = self.clone();
        SendFuture::new(async move { this.call_json("/write-floor", &()).await })
    }

    fn reservations_committed(
        &self,
        generation: u32,
    ) -> impl Future<Output = std::result::Result<u64, KekLedgerError>> + Send {
        let this = self.clone();
        SendFuture::new(async move {
            this.call_json("/reservations-committed", &GenerationRequest { generation })
                .await
        })
    }
}

#[cfg(feature = "test-support")]
impl collaboration_central_core::kek_ledger::KekLedgerTestSupport for WorkerFleetRegistry {
    fn seed_reservation_count(
        &self,
        generation: u32,
        count: u64,
    ) -> impl Future<Output = std::result::Result<(), KekLedgerError>> + Send {
        let this = self.clone();
        SendFuture::new(async move {
            this.call_json(
                "/test/seed-reservation-count",
                &SeedCountRequest { generation, count },
            )
            .await
        })
    }
}
