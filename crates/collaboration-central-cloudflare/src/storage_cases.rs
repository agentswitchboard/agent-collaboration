//! Test-support routes for the storage boundary's workerd cases (Verification O1).
//! Built only with the non-default `test-support` feature; the production bundle
//! check proves these routes absent.

#[path = "storage_cases/approval_store_witness.rs"]
mod approval_store_witness;
#[path = "storage_cases/case_object.rs"]
mod case_object;
#[path = "storage_cases/case_steps.rs"]
mod case_steps;
#[path = "storage_cases/keep_warm_cases.rs"]
mod keep_warm_cases;
#[path = "storage_cases/session_cases.rs"]
mod session_cases;

pub use case_object::StorageCaseObject;

use case_steps::CaseStoreCall;
use central_storage::StoreCall;
use worker::{Env, Headers, Method, Request, RequestInit, Response, Result, js_sys};

const STORAGE_PREFIX: &str = "/test-support/storage/";
const CALL_STORE_PREFIX: &str = "/test-support/call-store/";
const DRIVER_PREFIX: &str = "/test-support/driver/";

/// Answers a test-support route, or returns the request unanswered.
pub(crate) async fn route(
    request: Request,
    env: &Env,
) -> Result<std::result::Result<Response, Request>> {
    let request =
        match crate::workspace_central_object::workspace_cases::route(request, env).await? {
            Ok(response) => return Ok(Ok(response)),
            Err(request) => request,
        };
    let mut request = request;
    let path = request.path();
    if let Some(rest) = path.strip_prefix("/test-support/workspace-scan/") {
        let Some((id, operation @ ("logical-dump" | "seed-positive-control"))) =
            rest.split_once('/')
        else {
            return Ok(Ok(Response::error(
                "unknown workspace scan operation",
                404,
            )?));
        };
        if request.method() != Method::Post {
            return Ok(Ok(Response::error("expected POST", 405)?));
        }
        let workspace = workspace_ids::WorkspaceId::try_from(id.to_owned())
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        let address = crate::object_location::ObjectAddress::WorkspaceStore(workspace);
        let headers = Headers::new();
        headers.set(
            "x-central-object-address",
            &serde_json::to_string(&address)?,
        )?;
        headers.set("content-type", "application/json")?;
        let body = request.bytes().await?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
        let forwarded = Request::new_with_init(
            &format!("https://central.internal/test/workspace-{operation}"),
            &init,
        )?;
        let stub = crate::object_stub::stub(env, &address)?;
        return Ok(Ok(stub.fetch_with_request(forwarded).await?));
    }
    #[cfg(feature = "test-support")]
    if let Some(org) = path.strip_prefix("/test/raw-schedule-socket/") {
        // Keep normal machine authentication on the extra test socket.
        let organization = org.to_owned().try_into().map_err(|_| ());
        return Ok(Ok(crate::workspace_link_entry::forward(
            request,
            env,
            collaboration_central_core::central_link_gate::CentralLinkRoute::Machine,
            organization,
        )
        .await?));
    }
    if let Some(scenario) = path.strip_prefix(DRIVER_PREFIX) {
        return Ok(Ok(crate::driver_scenarios::route(scenario, env).await?));
    }
    if let Some(rest) = path.strip_prefix(STORAGE_PREFIX) {
        let Some((object, operation)) = rest.split_once('/') else {
            return Ok(Ok(Response::error("missing case operation", 404)?));
        };
        let headers = Headers::new();
        headers.set("x-case-object", object)?;
        if let Some(migrator) = request.headers().get("x-case-migrator")? {
            headers.set("x-case-migrator", &migrator)?;
        }
        let body = request.bytes().await?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(js_sys::Uint8Array::from(body.as_slice()).into()));
        let forwarded =
            Request::new_with_init(&format!("https://case.internal/{operation}"), &init)?;
        let stub = env
            .durable_object("STORAGE_CASES")?
            .id_from_name(object)?
            .get_stub()?;
        return Ok(Ok(stub.fetch_with_request(forwarded).await?));
    }
    if let Some(workspace) = path.strip_prefix(CALL_STORE_PREFIX) {
        let workspace = workspace_ids::WorkspaceId::try_from(workspace.to_owned())
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        let call = match request.json::<CaseStoreCall>().await? {
            CaseStoreCall::Batch(batch) => StoreCall::Batch(batch.into_batch()),
            CaseStoreCall::Read(read) => StoreCall::Read(read.statement()),
        };
        return Ok(Ok(Response::from_json(
            &crate::cloudflare_transport::call_widget_store(env, workspace, call.into()).await,
        )?));
    }
    Ok(Err(request))
}
