//! The global object's read-only portal and its separate internal membership calls.
use super::{DoStatementStore, FleetRegistryObject, WorkerFleetRegistry};
use crate::{
    worker_clock::WorkspaceClock,
    workspace_link_entry::{ENTRY_HEADER, empty},
};
use central_link_protocol::{
    mcp_control_plane_rpc::PRIVATE_MCP_PORTAL_ENTRY,
    organization_roster_rpc::{
        MAX_ORGANIZATION_ROSTER_BODY_BYTES, OrganizationRosterReply, OrganizationRosterRequest,
    },
};
use central_storage::StoreFailure;
use collaboration_central_core::{
    OrganizationRosterHttpPort, handle_organization_roster_body,
    kek_ledger::KekLedgerError,
    organization_roster::{
        OrganizationRosterError, OrganizationRosterPort, OrganizationRosterRecorder,
        OrganizationRosterStore,
    },
};
use fleet_identity_protocol::OrganizationId;
use futures_util::{TryStreamExt, future::BoxFuture};
use serde::{Deserialize, Serialize};
use sqlx_durable_object::DoConnection;
use worker::{Method, Request, Response, Result, send::SendFuture};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct OrganizationRequest {
    organization_id: OrganizationId,
}

pub(super) struct RegistryReader {
    pub(super) connection: DoConnection,
    pub(super) clock: WorkspaceClock,
}

impl OrganizationRosterHttpPort for RegistryReader {
    async fn answer_roster(
        &self,
        request: OrganizationRosterRequest,
    ) -> std::result::Result<OrganizationRosterReply, OrganizationRosterError> {
        let store = DoStatementStore::new(&self.connection);
        OrganizationRosterStore::new(&store, &self.clock)
            .answer(request)
            .await
    }
}

pub(crate) async fn bounded_body(request: Request) -> std::result::Result<Vec<u8>, u16> {
    let request: worker::HttpRequest = request.try_into().map_err(|_| 400u16)?;
    let mut incoming = request.into_body();
    let mut bytes = Vec::new();
    while let Some(chunk) = incoming.try_next().await.map_err(|_| 400u16)? {
        if chunk.len() > MAX_ORGANIZATION_ROSTER_BODY_BYTES.saturating_sub(bytes.len()) {
            return Err(413);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl FleetRegistryObject {
    pub(super) async fn handle_organization_roster(&self, request: Request) -> Result<Response> {
        if self.check_global_target(&request).is_err()
            || request
                .headers()
                .get(ENTRY_HEADER)
                .ok()
                .flatten()
                .as_deref()
                != Some(PRIVATE_MCP_PORTAL_ENTRY)
        {
            return empty(403);
        }
        #[cfg(feature = "test-support")]
        if request.headers().get("x-roster-caller-probe")?.is_some() {
            return empty(403);
        }
        if request.method() != Method::Post {
            return empty(405);
        }
        #[cfg(feature = "test-support")]
        if self.unavailable.get() {
            return empty(503);
        }
        let bytes = match bounded_body(request).await {
            Ok(bytes) => bytes,
            Err(status) => return empty(status),
        };
        let Ok(reader) = self.open_store().await else {
            return empty(503);
        };
        match handle_organization_roster_body(reader, &bytes).await {
            Ok(reply) => Response::from_json(&reply).or_else(|_| empty(503)),
            Err(status) => empty(status.as_u16()),
        }
    }

    pub(super) async fn roster_operation(
        &self,
        store: &DoStatementStore<'_>,
        body: OrganizationRequest,
        path: &str,
    ) -> Result<Response> {
        let roster = OrganizationRosterStore::new(store, &self.clock);
        let failure = |_| KekLedgerError::Store {
            failure: StoreFailure::Unavailable,
        };
        if path == "/organization-exists" {
            Response::from_json(
                &roster
                    .organization_exists(&body.organization_id)
                    .await
                    .map_err(failure),
            )
        } else {
            Response::from_json(
                &roster
                    .record_provisioned_organization(&body.organization_id)
                    .await
                    .map_err(failure),
            )
        }
    }
}

impl OrganizationRosterRecorder for WorkerFleetRegistry {
    fn record_provisioned_organization<'a>(
        &'a self,
        id: &'a OrganizationId,
    ) -> BoxFuture<'a, std::result::Result<(), StoreFailure>> {
        Box::pin(SendFuture::new(async move {
            self.call_json(
                "/record-provisioned-organization",
                &OrganizationRequest {
                    organization_id: id.clone(),
                },
            )
            .await
            .map_err(|_| StoreFailure::Unavailable)
        }))
    }
}

impl OrganizationRosterPort for WorkerFleetRegistry {
    fn organization_exists(
        &self,
        id: &OrganizationId,
    ) -> impl std::future::Future<Output = std::result::Result<bool, OrganizationRosterError>> + Send
    {
        SendFuture::new(async move {
            self.call_json(
                "/organization-exists",
                &OrganizationRequest {
                    organization_id: id.clone(),
                },
            )
            .await
            .map_err(|_| OrganizationRosterError::Store(StoreFailure::Unavailable))
        })
    }
}

#[cfg(feature = "test-support")]
pub(super) async fn delete_for_test(
    store: &DoStatementStore<'_>,
    body: OrganizationRequest,
) -> Result<Response> {
    use central_storage::{
        AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
        StatementBatch,
    };
    use collaboration_central_core::kek_ledger::StatementStore as _;
    let outcome = store
        .run_batch(StatementBatch {
            alarm: AlarmUpdate::Unchanged,
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "DELETE FROM organization_roster WHERE id = ?",
                    args: vec![SqlValue::Text(body.organization_id.into())],
                },
                expect: RowExpectation::Exactly(1),
            }],
        })
        .await;
    Response::from_json(&matches!(outcome, Ok(BatchOutcome::Applied { .. })))
}
