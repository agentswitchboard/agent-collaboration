//! The private MCP portal route as the Tokio host serves it on its owner-only
//! sign-in listener (the Cloudflare host serves the same body through its
//! private link entry). Each host only finds the organization's runtime; the
//! runtime decodes, checks and answers the call.
use crate::McpPortalEntryAnswer;
use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use central_link_protocol::mcp_control_plane_rpc::MCP_PORTAL_ROUTE;
use fleet_identity_protocol::OrganizationId;
use serde::Deserialize;
use std::future::Future;
use std::sync::Arc;

/// A host that can run one portal call in an organization's runtime.
pub trait McpPortalPort: Send + Sync + 'static {
    fn mcp_portal(
        &self,
        organization: OrganizationId,
        body: Bytes,
    ) -> impl Future<Output = fleet_engine::Answer<McpPortalEntryAnswer>> + Send;
}

/// Mount the portal route; only a private listener may serve it.
pub fn mcp_portal_router<Port: McpPortalPort>(port: Arc<Port>) -> Router {
    Router::new()
        .route(MCP_PORTAL_ROUTE, post(portal::<Port>))
        .with_state(port)
}

/// Used only to address the runtime; the runtime parses the whole body.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Addressed {
    organization_id: OrganizationId,
}

async fn portal<Port: McpPortalPort>(State(port): State<Arc<Port>>, body: Bytes) -> Response {
    let Ok(Addressed { organization_id }) = serde_json::from_slice(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = port.mcp_portal(organization_id.clone(), body).await;
    let response = match result.answer {
        McpPortalEntryAnswer::Answered(reply) => (StatusCode::OK, Json(reply)).into_response(),
        McpPortalEntryAnswer::BadRequest => StatusCode::BAD_REQUEST.into_response(),
        McpPortalEntryAnswer::Unavailable => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    crate::organization_signin_http::attach_after_reply(
        response,
        &organization_id,
        result.after_reply,
    )
}
