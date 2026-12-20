//! Private Worker entry and routing to the organization's modern central object:
//! sign-in's routes, and the MCP portal route the Dispatch & Vault Worker
//! reaches through its `CENTRAL_MCP` binding.

use collaboration_central_core::identity_contract::AUTHORIZATION_REVISIONS_ROUTE;
use fleet_contracts::{ORGANIZATION_STATEMENT_DIGEST_ROUTE, PROVISION_ORGANIZATION_ROUTE};

/// The `x-central-entry` value of a request the private sign-in entry built.
pub(crate) const PRIVATE_SIGNIN_ENTRY: &str = "private-signin";

pub(crate) fn is_signin_path(path: &str) -> bool {
    [
        PROVISION_ORGANIZATION_ROUTE,
        ORGANIZATION_STATEMENT_DIGEST_ROUTE,
        AUTHORIZATION_REVISIONS_ROUTE,
        "/internal/device-login-decisions",
        "/internal/machine-token-decisions",
    ]
    .contains(&path)
}

#[cfg(feature = "link")]
mod private_entry {
    use super::is_signin_path;
    use crate::object_location::ObjectAddress;
    use crate::{cloudflare_transport, http_body};
    use fleet_identity_protocol::OrganizationId;
    use serde::Deserialize;
    use worker::{Context, Env, Request, Response, Result, event};

    const ENTRY_HEADER: &str = "x-collaboration-central-entry";
    const LINK_ENTRY: &str = "collaboration-central-link-entry";

    /// Used only to address the object. Its runtime parses the whole request.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Addressed {
        organization_id: OrganizationId,
    }

    /// An empty refusal of a request whose body was never read; the peer must
    /// not reuse the connection.
    fn refused_unread(status: u16) -> Result<Response> {
        let headers = worker::Headers::new();
        headers.set("connection", "close")?;
        Ok(Response::empty()?.with_status(status).with_headers(headers))
    }

    #[event(fetch)]
    pub async fn main(request: Request, env: Env, _context: Context) -> Result<Response> {
        let response = forward(request, &env).await?;
        // A fetched response may carry an immutable header guard.
        let headers = response.headers().clone();
        headers.set(ENTRY_HEADER, LINK_ENTRY)?;
        Ok(response.with_headers(headers))
    }

    async fn forward_roster(request: Request, env: &Env) -> Result<Response> {
        use crate::fleet_registry_object::{
            FLEET_REGISTRY_BINDING, FLEET_REGISTRY_GLOBAL_NAME, FLEET_REGISTRY_TARGET_HEADER,
            roster::bounded_body,
        };
        use central_link_protocol::mcp_control_plane_rpc::PRIVATE_MCP_PORTAL_ENTRY;
        if request.method() != worker::Method::Post {
            return refused_unread(405);
        }
        let bytes = match bounded_body(request).await {
            Ok(bytes) => bytes,
            Err(status) => return refused_unread(status),
        };
        let forwarded = async {
            let stub = env
                .durable_object(FLEET_REGISTRY_BINDING)?
                .id_from_name(FLEET_REGISTRY_GLOBAL_NAME)?
                .get_stub()?;
            let headers = worker::Headers::new();
            headers.set("content-type", "application/json")?;
            headers.set(
                crate::workspace_link_entry::ENTRY_HEADER,
                PRIVATE_MCP_PORTAL_ENTRY,
            )?;
            headers.set(FLEET_REGISTRY_TARGET_HEADER, FLEET_REGISTRY_GLOBAL_NAME)?;
            let mut init = worker::RequestInit::new();
            init.with_method(worker::Method::Post)
                .with_headers(headers)
                .with_body(Some(
                    worker::js_sys::Uint8Array::from(bytes.as_slice()).into(),
                ));
            let forwarded = Request::new_with_init(
                "https://fleet-registry.internal/internal/organization-roster",
                &init,
            )?;
            stub.fetch_with_request(forwarded).await
        }
        .await;
        forwarded.or_else(|_| crate::workspace_link_entry::empty(503))
    }

    async fn forward(request: Request, env: &Env) -> Result<Response> {
        use central_link_protocol::mcp_control_plane_rpc::{
            MCP_PORTAL_ROUTE, PRIVATE_MCP_PORTAL_ENTRY,
        };
        // Route and method are judged before any body is read, so no caller can
        // make the entry buffer a 2 MiB upload it will refuse.
        let path = request.path();
        if path == central_link_protocol::organization_roster_rpc::ORGANIZATION_ROSTER_ROUTE {
            return forward_roster(request, env).await;
        }
        let entry = if is_signin_path(&path) {
            super::PRIVATE_SIGNIN_ENTRY
        } else if path == MCP_PORTAL_ROUTE {
            PRIVATE_MCP_PORTAL_ENTRY
        } else {
            return refused_unread(404);
        };
        if request.method() != worker::Method::Post {
            return refused_unread(405);
        }
        let request: worker::HttpRequest = request.try_into()?;
        let (mut parts, body) = request.into_parts();
        let body = match http_body::complete(body).await? {
            http_body::BodyCompletion::Complete(body) => body,
            http_body::BodyCompletion::OverLimit => return http_body::over_limit(),
        };
        // Completion above has already enforced the upload bound.
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|_| worker::Error::RustError("sign-in body unavailable".into()))?;
        let Ok(Addressed { organization_id }) = serde_json::from_slice(&bytes) else {
            return Response::empty().map(|response| response.with_status(400));
        };
        let address = ObjectAddress::Central(organization_id);
        let stub = match cloudflare_transport::stub(env, &address) {
            Ok(stub) => stub,
            Err(_) => return Response::empty().map(|response| response.with_status(503)),
        };
        // Overwrites any caller-supplied value: only this entry speaks for
        // sign-in and for the MCP portal.
        parts.headers.insert(
            crate::workspace_link_entry::ENTRY_HEADER,
            http::HeaderValue::from_static(entry),
        );
        parts.headers.insert(
            "x-central-object-address",
            http::HeaderValue::from_str(&serde_json::to_string(&address)?)
                .map_err(|_| worker::Error::RustError("central address unavailable".into()))?,
        );
        let request = http::Request::from_parts(parts, axum::body::Body::from(bytes));
        match stub.fetch_with_request(request.try_into()?).await {
            Ok(response) => Ok(response),
            Err(_) => Response::empty().map(|response| response.with_status(503)),
        }
    }
}
