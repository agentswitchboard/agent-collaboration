//! Cloudflare capabilities for the shared asynchronous application core.
#![forbid(unsafe_code)]
mod central_entry_header;
#[cfg(not(feature = "link"))]
mod cloudflare_transport;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod driver_scenarios;
mod http_body;
#[cfg(not(feature = "link"))]
mod kek_ledger_object;
mod object_location;
#[cfg(not(feature = "link"))]
mod object_migrations;
mod object_stub;
mod organization_signin_link;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod receipt_witness;
#[cfg_attr(
    not(feature = "test-support"),
    expect(
        dead_code,
        reason = "HMAC and ML-DSA verification ports are wired by sessions/DEL-23 and mac-cutover/DEL-15"
    )
)]
#[cfg(not(feature = "link"))]
mod runtime_crypto;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod runtime_crypto_cases;
#[cfg(not(feature = "link"))]
mod sign_in_crypto;
#[cfg(not(feature = "link"))]
mod sign_in_trust;
#[cfg(not(feature = "link"))]
mod signin_observation;
#[cfg(not(feature = "link"))]
mod statement_store;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod storage_cases;
#[cfg(not(feature = "link"))]
mod store_wire;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod ticket_custody_cases;
#[cfg(not(feature = "link"))]
mod worker_clock;
#[cfg(not(feature = "link"))]
mod worker_ticket_custody;
#[cfg(not(feature = "link"))]
#[path = "observability/worker_tracing.rs"]
mod worker_tracing;
#[cfg(not(feature = "link"))]
mod workspace_approval_transactions;
#[cfg(not(feature = "link"))]
mod workspace_central_object;
#[cfg(not(feature = "link"))]
mod workspace_link_entry;
#[cfg(all(feature = "test-support", not(feature = "link")))]
mod workspace_rpc_fixture;
#[cfg(not(feature = "link"))]
mod workspace_session_transactions;
#[cfg(not(feature = "link"))]
mod workspace_store_object;
#[cfg(all(feature = "test-support", not(feature = "link")))]
pub use driver_scenarios::DriverScenarioObject;
#[cfg(not(feature = "link"))]
pub use kek_ledger_object::KekLedgerObject;
#[cfg(all(feature = "test-support", not(feature = "link")))]
pub use storage_cases::StorageCaseObject;
#[cfg(not(feature = "link"))]
pub use workspace_central_object::CentralObject;
#[cfg(not(feature = "link"))]
pub use workspace_central_object::workspace_typed_link::call_machine;
#[cfg(not(feature = "link"))]
pub use workspace_store_object::WorkspaceStoreObject;

/// Carrier-facing ingress for the machine `/link` and the person `/ws/web` and
/// `/ws/cli` routes. Every other path, the retired `/person-link` included, is 404.
#[cfg(not(feature = "link"))]
#[worker::event(fetch)]
pub async fn main(
    request: worker::Request,
    env: worker::Env,
    _context: worker::Context,
) -> worker::Result<worker::Response> {
    worker_tracing::install();
    #[cfg(feature = "test-support")]
    if let Some(response) = workspace_link_entry::front_door_probe::route(&request.path()) {
        return response;
    }
    #[cfg(feature = "test-support")]
    if let Some(response) = workspace_link_entry::front_door_probe::unmarked(&request, &env).await {
        return response;
    }
    #[cfg(feature = "test-support")]
    let request = match runtime_crypto_cases::route(request).await? {
        Ok(response) => return Ok(response),
        Err(request) => request,
    };
    #[cfg(feature = "test-support")]
    let request = match ticket_custody_cases::route(request, &env).await? {
        Ok(response) => return Ok(response),
        Err(request) => request,
    };
    #[cfg(feature = "test-support")]
    let request = match storage_cases::route(request, &env).await? {
        Ok(response) => return Ok(response),
        Err(request) => request,
    };
    if let Some((route, organization)) = workspace_link_entry::link_route(&request.path()) {
        return workspace_link_entry::forward(request, &env, route, organization).await;
    }
    worker::Response::error("no such route", 404)
}
