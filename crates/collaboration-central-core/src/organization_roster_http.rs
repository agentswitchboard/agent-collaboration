//! The private roster route always refuses with an empty body.
pub use crate::organization_roster::OrganizationRosterError as OrganizationRosterHttpError;
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::State,
    response::{IntoResponse, Response},
    routing::post,
};
use central_link_protocol::{
    mcp_control_plane_rpc::PRIVATE_MCP_PORTAL_ENTRY,
    organization_roster_rpc::{
        MAX_ORGANIZATION_ROSTER_BODY_BYTES, ORGANIZATION_ROSTER_ROUTE, OrganizationRosterReply,
        OrganizationRosterRequest,
    },
};
use http::{HeaderMap, StatusCode};
use std::{future::Future, sync::Arc};

pub trait OrganizationRosterHttpPort: Send + Sync + 'static {
    fn answer_roster(
        &self,
        request: OrganizationRosterRequest,
    ) -> impl Future<Output = Result<OrganizationRosterReply, OrganizationRosterHttpError>> + Send;
}

pub async fn handle_organization_roster_body(
    port: &impl OrganizationRosterHttpPort,
    body: &[u8],
) -> Result<OrganizationRosterReply, StatusCode> {
    if body.len() > MAX_ORGANIZATION_ROSTER_BODY_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let request = serde_json::from_slice(body).map_err(|_| StatusCode::BAD_REQUEST)?;
    port.answer_roster(request)
        .await
        .map_err(|error| match error {
            OrganizationRosterHttpError::InvalidCursor => StatusCode::BAD_REQUEST,
            OrganizationRosterHttpError::Store(_) => StatusCode::SERVICE_UNAVAILABLE,
        })
}

async fn roster_post<P: OrganizationRosterHttpPort>(
    State(port): State<Arc<P>>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, StatusCode> {
    let mut entries = headers.get_all("x-central-entry").iter();
    if !entries
        .next()
        .is_some_and(|value| value == PRIVATE_MCP_PORTAL_ENTRY)
        || entries.next().is_some()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let bytes = to_bytes(body, MAX_ORGANIZATION_ROSTER_BODY_BYTES)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
    let reply = handle_organization_roster_body(port.as_ref(), &bytes).await?;
    Ok(axum::Json(reply).into_response())
}

pub fn organization_roster_router<P: OrganizationRosterHttpPort>(port: Arc<P>) -> Router {
    Router::new()
        .route(ORGANIZATION_ROSTER_ROUTE, post(roster_post::<P>))
        .with_state(port)
}
