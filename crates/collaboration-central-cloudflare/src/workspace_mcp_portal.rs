//! The private MCP portal route on `CentralObject` (`switchboard-mcp-portal`
//! DEL-MP-1a, M2). Only the private link entry reaches it, and only with
//! `x-central-entry: private-mcp-portal`; the object checks that header and
//! its physical organization before this runs. Core decodes, addresses and
//! answers the call; this module only moves the bytes.
use super::{CentralObject, ColdAlarmStart};
use collaboration_central_core::McpPortalEntryAnswer;
use fleet_identity_protocol::OrganizationId;
use worker::{Request, Response, Result};

impl CentralObject {
    pub(super) async fn handle_mcp_portal(
        &self,
        organization: OrganizationId,
        request: Request,
    ) -> Result<Response> {
        if request.method() != worker::Method::Post {
            return Response::empty().map(|response| response.with_status(405));
        }
        let runtime = match self
            .runtime_checked(organization.clone(), ColdAlarmStart::RecoverOverdueWakes)
            .await
        {
            Ok(runtime) => runtime,
            Err(_) => return Response::empty().map(|response| response.with_status(503)),
        };
        let request: worker::HttpRequest = request.try_into()?;
        let (_, body) = request.into_parts();
        let body = match crate::http_body::complete(body).await? {
            crate::http_body::BodyCompletion::Complete(body) => body,
            crate::http_body::BodyCompletion::OverLimit => return crate::http_body::over_limit(),
        };
        // Completion above has already enforced the upload bound.
        let bytes = axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|_| worker::Error::RustError("portal body unavailable".into()))?;
        let answer = {
            let _scope = runtime.live_change_scope();
            runtime.handle_mcp_portal_body(&organization, &bytes).await
        };
        self.flush_ready_mail(&runtime).await;
        let response = match answer.answer {
            McpPortalEntryAnswer::Answered(reply) => Response::from_json(&reply),
            McpPortalEntryAnswer::BadRequest => {
                Response::empty().map(|response| response.with_status(400))
            }
            McpPortalEntryAnswer::Unavailable => {
                Response::empty().map(|response| response.with_status(503))
            }
        }?;
        self.write_http_reply(response, runtime, answer.after_reply)
    }
}
