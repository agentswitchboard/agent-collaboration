//! Cloudflare capabilities for the shared asynchronous application core.
#![forbid(unsafe_code)]
#![cfg_attr(
    feature = "link",
    expect(
        dead_code,
        reason = "the private link build shares object exports but mounts only its private fetch entry"
    )
)]
mod cloudflare_transport;
#[cfg(feature = "test-support")]
mod driver_scenarios;
mod fleet_registry_object;
mod http_body;
mod object_location;
mod object_migrations;
mod organization_signin_link;
#[cfg(feature = "test-support")]
mod receipt_witness;
#[cfg_attr(
    not(feature = "test-support"),
    expect(
        dead_code,
        reason = "HMAC and ML-DSA verification ports are wired by sessions/DEL-23 and mac-cutover/DEL-15"
    )
)]
mod runtime_crypto;
#[cfg(feature = "test-support")]
mod runtime_crypto_cases;
mod sign_in_crypto;
mod sign_in_trust;
mod signin_observation;
mod statement_store;
#[cfg(feature = "test-support")]
mod storage_cases;
mod store_wire;
#[cfg(feature = "test-support")]
mod ticket_custody_cases;
mod worker_clock;
mod worker_ticket_custody;
mod workspace_approval_transactions;
mod workspace_central_object;
mod workspace_link_entry;
#[cfg(feature = "test-support")]
mod workspace_rpc_fixture;
mod workspace_session_transactions;
mod workspace_store_object;
#[cfg(feature = "test-support")]
pub use driver_scenarios::DriverScenarioObject;
pub use fleet_registry_object::FleetRegistryObject;
#[cfg(feature = "test-support")]
pub use storage_cases::StorageCaseObject;
pub use workspace_central_object::CentralObject;
pub use workspace_central_object::workspace_typed_link::call_machine;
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
