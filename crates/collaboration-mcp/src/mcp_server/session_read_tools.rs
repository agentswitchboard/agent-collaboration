//! The session read tools on `/mcp/session` (`mac-cutover/DEL-15`, R43; Lead decisions G2, G3):
//! inspect, page, follow, search and waiting approvals, answered through the read service's
//! guarded port and handed to the HTTP body through [`GuardedHttpRelease`].
//!
//! Unary tools answer `application/json` with the call's reply as the tool result's structured
//! content. Follow answers `text/event-stream`: every frame but the end is a
//! `notifications/switchboard/session_follow_frame` notification, and the end frame is the
//! call's final result. A caller without a read credential for the tool, a refused credential
//! and malformed arguments (an old three-part address included, at any depth) all get the one
//! refusal, before anything is looked up; a ticket the authority cannot check now gets the
//! machine-wide unavailable ending.

use std::sync::Arc;

use axum::{
    body::{Body, Bytes},
    http::header,
    response::Response,
};
use collaboration_protocol::ProviderIdentity;
use collaboration_service::CollaborationApplication;
use rmcp::model::{CallToolResult, RequestId, ServerJsonRpcMessage, ServerResult, Tool};
use serde::{Serialize, de::DeserializeOwned};
use switchboard_session_calls::{
    FollowEnd, FollowFrame, FollowRequest, FrameOrdinal, InspectRequest, InspectResponse,
    LoadResponse, MachineReadEnding, PageRequest, PageResponse, SearchRequest, SearchResponse,
    SessionCallResponse, SessionReadEnding, UnavailableReason, WaitingApprovalsRequest,
    WaitingApprovalsResponse,
};
use switchboard_session_payloads::{LoadQuery, LoadRequest};
use switchboard_session_ports::{
    GuardedFollowFrames, GuardedReply, GuardedSessionReadPort, VerifiedReadPrincipal,
};
use switchboard_session_read_service::{ReadConnection, ReadFollow};
use tokio_util::sync::CancellationToken;
use workspace_ids::MachineId;

use super::guarded_release::{GuardedHttpRelease, HandedOver};
use super::session_read_loads::{LoadContext, SavedSessionLoads, load, load_query};
use crate::SessionReadAdmission;
use crate::session_read_admission::{ReadCaller, SessionReadTool, VerifiedHttpCaller};

/// The notification each follow frame but the end is sent as (Lead decision G2).
pub(crate) const FOLLOW_FRAME_NOTIFICATION: &str = "notifications/switchboard/session_follow_frame";
/// The follow frames one reader's body holds unsent before the follow waits for it.
const FOLLOW_UNSENT_FRAMES: usize = 16;

/// What `/mcp/session` serves the session read tools from, from the Router's assembly.
#[derive(Clone)]
pub struct SessionReadServing {
    /// What read credentials are checked against.
    pub admission: SessionReadAdmission,
    /// The listener's one reader connection: page pins outlive a single HTTP request.
    pub reader: Arc<ReadConnection>,
    /// Where a load finds the saved session's record.
    pub loads: Arc<dyn SavedSessionLoads>,
    /// The Mac's owner, who requests and approves every admitted load.
    pub local_owner: ProviderIdentity,
}

/// The read tools this handler answers, and the ones it lists.
pub(crate) const SERVED_READ_TOOLS: [SessionReadTool; 7] = SessionReadTool::ALL;

/// One read tool call as it arrived.
pub(crate) struct ReadCall {
    pub(crate) id: RequestId,
    pub(crate) tool: SessionReadTool,
    pub(crate) arguments: serde_json::Value,
}

/// How a call ends before anything about a session is looked up.
#[derive(Clone, Copy, Debug)]
enum EndedBeforeLookup {
    /// The one refusal: no read credential for the tool, a refused credential, or arguments
    /// that are not the contract's request (an old three-part address included).
    Refused,
    /// A ticket the authority cannot check now.
    Unavailable,
}

/// Who a call reads as.
fn read_as(
    caller: Option<&VerifiedHttpCaller>,
    tool: SessionReadTool,
) -> Result<VerifiedReadPrincipal, EndedBeforeLookup> {
    match caller {
        Some(VerifiedHttpCaller::Reader(ReadCaller::AuthorityUnavailable)) => {
            Err(EndedBeforeLookup::Unavailable)
        }
        Some(VerifiedHttpCaller::Reader(reader)) => reader
            .principal_for(tool)
            .cloned()
            .ok_or(EndedBeforeLookup::Refused),
        Some(VerifiedHttpCaller::Agent(_)) | None => Err(EndedBeforeLookup::Refused),
    }
}

/// The call's principal and its typed request, decoded strictly.
fn admitted<Request: DeserializeOwned>(
    read_as: Result<VerifiedReadPrincipal, EndedBeforeLookup>,
    arguments: serde_json::Value,
) -> Result<(VerifiedReadPrincipal, Request), EndedBeforeLookup> {
    let principal = read_as?;
    let request = serde_json::from_value(arguments).map_err(|_| EndedBeforeLookup::Refused)?;
    Ok((principal, request))
}

fn targeted_ending<Body>(
    ended: EndedBeforeLookup,
    machine_id: &MachineId,
) -> SessionCallResponse<Body> {
    match ended {
        EndedBeforeLookup::Unavailable => SessionCallResponse::PreTargetEnding {
            ending: MachineReadEnding::Unavailable {
                machine_id: machine_id.clone(),
                reason: UnavailableReason::AuthorityUnavailable,
            },
        },
        EndedBeforeLookup::Refused => SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused,
        },
    }
}

fn search_ending(ended: EndedBeforeLookup, machine_id: &MachineId) -> SearchResponse {
    SearchResponse::Ending {
        ending: match ended {
            EndedBeforeLookup::Unavailable => MachineReadEnding::Unavailable {
                machine_id: machine_id.clone(),
                reason: UnavailableReason::AuthorityUnavailable,
            },
            EndedBeforeLookup::Refused => MachineReadEnding::Refused,
        },
    }
}

/// A JSON-RPC result carrying `reply` as the tool result's structured content.
fn result_message(id: &RequestId, reply: &impl Serialize) -> serde_json::Value {
    let structured = serde_json::to_value(reply).unwrap_or(serde_json::Value::Null);
    let message = ServerJsonRpcMessage::response(
        ServerResult::CallToolResult(CallToolResult::structured(structured)),
        id.clone(),
    );
    serde_json::to_value(message).unwrap_or(serde_json::Value::Null)
}

fn json_bytes(value: &serde_json::Value) -> Bytes {
    Bytes::from(serde_json::to_vec(value).unwrap_or_default())
}

/// One follow frame as an SSE event: the end frame is the call's result, any other a
/// notification.
fn follow_event(id: &RequestId, frame: &FollowFrame) -> Bytes {
    let message = match frame {
        FollowFrame::End { .. } => result_message(id, frame),
        _ => serde_json::json!({
            "jsonrpc": "2.0",
            "method": FOLLOW_FRAME_NOTIFICATION,
            "params": { "frame": frame },
        }),
    };
    Bytes::from(format!(
        "data: {}\n\n",
        serde_json::to_string(&message).unwrap_or_default()
    ))
}

/// Answers one read tool call. `admission` is the listener's request slot, held until the
/// call, a follow's whole stream included, has ended.
pub(crate) async fn answer<Slot: Send + 'static>(
    serving: &SessionReadServing,
    application: &CollaborationApplication,
    call: ReadCall,
    caller: Option<&VerifiedHttpCaller>,
    admission: Slot,
    shutdown: CancellationToken,
) -> Response {
    let reader = &serving.reader;
    let machine_id = reader.machine_id();
    let read_as = read_as(caller, call.tool);
    let id = call.id;
    match call.tool {
        SessionReadTool::Inspect => {
            let reply = match admitted::<InspectRequest>(read_as, call.arguments) {
                Ok((principal, request)) => reader.inspect_guarded(&principal, request).await,
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<InspectResponse>(&id, reply).await
        }
        SessionReadTool::Page => {
            let reply = match admitted::<PageRequest>(read_as, call.arguments) {
                Ok((principal, request)) => reader.page_guarded(&principal, request).await,
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<PageResponse>(&id, reply).await
        }
        SessionReadTool::WaitingApprovals => {
            let reply = match admitted::<WaitingApprovalsRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    reader.waiting_approvals_guarded(&principal, request).await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<WaitingApprovalsResponse>(&id, reply).await
        }
        SessionReadTool::Search => {
            let reply = match admitted::<SearchRequest>(read_as, call.arguments) {
                Ok((principal, request)) => reader.search_guarded(&principal, request).await,
                Err(ended) => GuardedReply::unfenced(search_ending(ended, machine_id)),
            };
            unary::<SearchResponse>(&id, reply).await
        }
        SessionReadTool::Follow => {
            let follow = match admitted::<FollowRequest>(read_as, call.arguments) {
                Ok((principal, request)) => Some(reader.follow_guarded(&principal, request).await),
                Err(_) => None,
            };
            follow_stream(id, follow, admission, shutdown).await
        }
        SessionReadTool::Load | SessionReadTool::LoadQuery => {
            let context = LoadContext {
                reader,
                loads: serving.loads.as_ref(),
                application,
                local_owner: &serving.local_owner,
            };
            let reply = if call.tool == SessionReadTool::Load {
                match admitted::<LoadRequest>(read_as, call.arguments) {
                    Ok((principal, request)) => load(&context, &principal, request).await,
                    Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
                }
            } else {
                match admitted::<LoadQuery>(read_as, call.arguments) {
                    Ok((principal, query)) => load_query(&context, &principal, query).await,
                    Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
                }
            };
            unary::<LoadResponse>(&id, reply).await
        }
    }
}

async fn unary<Reply: Serialize>(id: &RequestId, reply: GuardedReply<Reply>) -> Response {
    let (release, body) = GuardedHttpRelease::channel(1);
    let _handed_over = release
        .send(reply, |reply| json_bytes(&result_message(id, reply)))
        .await;
    drop(release);
    response(body, "application/json")
}

async fn follow_stream<Slot: Send + 'static>(
    id: RequestId,
    follow: Option<ReadFollow>,
    admission: Slot,
    shutdown: CancellationToken,
) -> Response {
    let (release, body) = GuardedHttpRelease::channel(FOLLOW_UNSENT_FRAMES);
    let Some(mut follow) = follow else {
        let refused = FollowFrame::End {
            ordinal: FrameOrdinal::FIRST,
            end: FollowEnd::Refused,
        };
        let _handed_over = release
            .send(GuardedReply::unfenced(refused), |frame| {
                follow_event(&id, frame)
            })
            .await;
        drop(release);
        return response(body, "text/event-stream");
    };
    tokio::spawn(async move {
        let _admission = admission;
        loop {
            let frame = tokio::select! {
                frame = follow.next_guarded_frame() => frame,
                () = release.reader_gone() => None,
                () = shutdown.cancelled() => None,
            };
            let Some(frame) = frame else { break };
            let end = matches!(frame.reply(), FollowFrame::End { .. });
            let handed_over = release.send(frame, |frame| follow_event(&id, frame)).await;
            if end || handed_over != HandedOver::Reply {
                break;
            }
        }
    });
    response(body, "text/event-stream")
}

fn response(body: Body, content_type: &'static str) -> Response {
    let mut response = Response::new(body);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type),
    );
    if content_type == "text/event-stream" {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-cache"),
        );
    }
    response
}

/// The read tools `/mcp/session` lists, each taking its request object as its arguments and
/// answering its reply as structured content.
pub(crate) fn read_tool_catalog() -> Vec<Tool> {
    SERVED_READ_TOOLS
        .into_iter()
        .map(|tool| {
            let (input, output, description) = match tool {
                SessionReadTool::Inspect => (
                    schema::<InspectRequest>(),
                    schema::<InspectResponse>(),
                    "Reports whether a session is ready to watch, saved but not loaded, or unavailable. Never loads it.",
                ),
                SessionReadTool::Page => (
                    schema::<PageRequest>(),
                    schema::<PageResponse>(),
                    "Reads a bounded page of a session's saved items as of one pinned event.",
                ),
                SessionReadTool::Follow => (
                    schema::<FollowRequest>(),
                    schema::<FollowFrame>(),
                    "Watches one session: saved events after a place, then live ones, as SSE notifications; the end frame is the result. Never creates or loads a session.",
                ),
                SessionReadTool::Search => (
                    schema::<SearchRequest>(),
                    schema::<SearchResponse>(),
                    "Searches the sessions the caller may read on this machine.",
                ),
                SessionReadTool::WaitingApprovals => (
                    schema::<WaitingApprovalsRequest>(),
                    schema::<WaitingApprovalsResponse>(),
                    "Lists the approvals a session was waiting on as of one pinned event; live actionable approvals are unavailable here.",
                ),
                SessionReadTool::Load => (
                    schema::<LoadRequest>(),
                    schema::<LoadResponse>(),
                    "Loads a saved session under an operation id the caller holds. Only the Mac's local owner may load.",
                ),
                SessionReadTool::LoadQuery => (
                    schema::<LoadQuery>(),
                    schema::<LoadResponse>(),
                    "Reads where one load of a session stands, by the operation id its caller holds.",
                ),
            };
            let mut definition = Tool::new(tool.name(), description, Arc::new(input));
            definition.output_schema = Some(Arc::new(object_rooted(output)));
            definition
        })
        .collect()
}

/// An output schema as MCP clients take it, as the library tools' schemas are made: an object
/// root, and no boolean subschema. Every reply the read tools send is a JSON object.
fn object_rooted(
    schema: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut schema = serde_json::Value::Object(schema);
    super::normalize_boolean_json_schemas(&mut schema);
    let serde_json::Value::Object(mut fields) = schema else {
        return serde_json::Map::new();
    };
    fields
        .entry("type".to_owned())
        .or_insert_with(|| serde_json::Value::String("object".to_owned()));
    fields
}

fn schema<Shape: schemars::JsonSchema>() -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(schemars::schema_for!(Shape)) {
        Ok(serde_json::Value::Object(fields)) => fields,
        _ => serde_json::Map::new(),
    }
}
