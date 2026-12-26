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
//! machine-wide unavailable ending, a follow included (`MAC-CUTOVER-DEL-15-PLAN.md` §3.3).
//!
//! Each logical reader reads through its own connection from the listener's pool (R52). A
//! follow's `max_bytes` bounds every data frame (event, baseline, open text, text addition) as
//! encoded for the wire, framing included: none larger is ever queued, and the body holds at most
//! one at a time (R39; Verifier F7). The one end frame that closes a stream is the exception: it
//! is sent once, whatever its size, as the follow's own queue sends its end, since a typed end
//! frame cannot fit a budget as small as the contract allows.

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
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FrameOrdinal, InspectRequest,
    InspectResponse, LoadResponse, MachineReadEnding, PageRequest, PageResponse, SearchRequest,
    SearchResponse, SessionCallResponse, SessionPosition, SessionReadEnding, UnavailableReason,
    WaitingApprovalsRequest, WaitingApprovalsResponse,
};
use switchboard_session_command_service::SessionCommandService;
use switchboard_session_payloads::{LoadQuery, LoadRequest};
use switchboard_session_ports::{
    GuardedFollowFrames, GuardedReply, GuardedSessionReadPort, VerifiedReadPrincipal,
};
use switchboard_session_read_service::{ReadConnection, ReadFollow};
use tokio_util::sync::CancellationToken;
use workspace_ids::{MachineId, SessionReadAddress};

use super::guarded_release::{GuardedHttpRelease, HandedOver};
use super::read_connection_pool::{McpSessionId, ReadConnectionPool, ReaderKey};
use super::session_read_loads::{LoadContext, SavedSessionLoads, load, load_query};
use crate::SessionReadAdmission;
use crate::session_read_admission::{ReadCaller, SessionReadTool, VerifiedHttpCaller};

/// The notification each follow frame but the end is sent as (Lead decision G2).
pub(crate) const FOLLOW_FRAME_NOTIFICATION: &str = "notifications/switchboard/session_follow_frame";

/// What `session_read_follow` answers as its result, and what its listed output schema says
/// (Verifier F8): the stream's end frame, or, when the authority cannot check the caller's
/// ticket now, the machine-wide ending as one JSON reply. Both replies are built from it.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(untagged)]
enum FollowToolOutput<'frame> {
    End(&'frame FollowFrame),
    PreTarget(FollowPreTargetEnding),
}

/// A follow that ended before the Router looked the session up: the read tools' pre-target
/// ending, on the same wire as theirs.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum FollowPreTargetEnding {
    PreTargetEnding { ending: MachineReadEnding },
}

/// What `/mcp/session` serves the session read and command tools from, from the Router's
/// assembly.
#[derive(Clone)]
pub struct SessionReadServing {
    /// What read credentials are checked against; the command tools take the same callers.
    pub admission: SessionReadAdmission,
    /// Every logical reader's own connection: page pins outlive a single HTTP request.
    pub readers: Arc<ReadConnectionPool>,
    /// Where a load finds the saved session's record.
    pub loads: Arc<dyn SavedSessionLoads>,
    /// The Mac's owner, who requests and approves every admitted load.
    pub local_owner: ProviderIdentity,
    /// The Router's command owner, which the command tools drive (`mac-cutover/DEL-16`):
    /// `None` when the Router runs no managed agents, and then no command tool is answered.
    pub commands: Option<SessionCommandService>,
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
pub(super) enum EndedBeforeLookup {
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
        Some(VerifiedHttpCaller::Agent(_) | VerifiedHttpCaller::PendingAgent(_)) | None => {
            Err(EndedBeforeLookup::Refused)
        }
    }
}

/// The call's principal and its typed request, decoded strictly.
pub(super) fn admitted<Request: DeserializeOwned>(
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
pub(super) fn result_message(id: &RequestId, reply: &impl Serialize) -> serde_json::Value {
    let structured = serde_json::to_value(reply).unwrap_or(serde_json::Value::Null);
    let message = ServerJsonRpcMessage::response(
        ServerResult::CallToolResult(CallToolResult::structured(structured)),
        id.clone(),
    );
    serde_json::to_value(message).unwrap_or(serde_json::Value::Null)
}

pub(super) fn json_bytes(value: &serde_json::Value) -> Bytes {
    Bytes::from(serde_json::to_vec(value).unwrap_or_default())
}

/// One follow frame as an SSE event: the end frame is the call's result, any other a
/// notification.
fn follow_event(id: &RequestId, frame: &FollowFrame) -> Bytes {
    let message = match frame {
        FollowFrame::End { .. } => result_message(id, &FollowToolOutput::End(frame)),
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

/// What a load needs besides the call, reading through `reader`.
fn load_context<'serving>(
    serving: &'serving SessionReadServing,
    application: &'serving CollaborationApplication,
    reader: &'serving ReadConnection,
) -> LoadContext<'serving> {
    LoadContext {
        reader,
        loads: serving.loads.as_ref(),
        application,
        local_owner: &serving.local_owner,
    }
}

/// Answers one read tool call. `mcp_session` is the MCP session the caller's client named,
/// which with the caller's person picks its reader; `admission` is the listener's request
/// slot, held until the call, a follow's whole stream included, has ended.
pub(crate) async fn answer<Slot: Send + 'static>(
    serving: &SessionReadServing,
    application: &CollaborationApplication,
    call: ReadCall,
    caller: Option<&VerifiedHttpCaller>,
    mcp_session: Option<McpSessionId>,
    admission: Slot,
    shutdown: CancellationToken,
) -> Response {
    let readers = serving.readers.as_ref();
    let reader = |principal: &VerifiedReadPrincipal| {
        readers.reader(ReaderKey::new(principal, mcp_session.clone()))
    };
    let machine_id = readers.machine_id();
    let read_as = read_as(caller, call.tool);
    let id = call.id;
    match call.tool {
        SessionReadTool::Inspect => {
            let reply = match admitted::<InspectRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    reader(&principal)
                        .inspect_guarded(&principal, request)
                        .await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<InspectResponse>(&id, reply).await
        }
        SessionReadTool::Page => {
            let reply = match admitted::<PageRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    reader(&principal).page_guarded(&principal, request).await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<PageResponse>(&id, reply).await
        }
        SessionReadTool::WaitingApprovals => {
            let reply = match admitted::<WaitingApprovalsRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    reader(&principal)
                        .waiting_approvals_guarded(&principal, request)
                        .await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<WaitingApprovalsResponse>(&id, reply).await
        }
        SessionReadTool::Search => {
            let reply = match admitted::<SearchRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    reader(&principal).search_guarded(&principal, request).await
                }
                Err(ended) => GuardedReply::unfenced(search_ending(ended, machine_id)),
            };
            unary::<SearchResponse>(&id, reply).await
        }
        SessionReadTool::Follow => match admitted::<FollowRequest>(read_as, call.arguments) {
            Ok((principal, request)) => {
                let address = request.address.clone();
                let max_bytes = usize::try_from(request.max_bytes.get()).unwrap_or(usize::MAX);
                let follow = reader(&principal).follow_guarded(&principal, request).await;
                let transport = FollowTransport {
                    follow,
                    address,
                    max_bytes,
                };
                follow_stream(id, Some(transport), admission, shutdown).await
            }
            // The machine-wide unavailable ending, as every other read tool answers it: the
            // follow never started, so it has no stream to end.
            Err(EndedBeforeLookup::Unavailable) => {
                let ending = FollowToolOutput::PreTarget(FollowPreTargetEnding::PreTargetEnding {
                    ending: MachineReadEnding::Unavailable {
                        machine_id: machine_id.clone(),
                        reason: UnavailableReason::AuthorityUnavailable,
                    },
                });
                unary(&id, GuardedReply::unfenced(ending)).await
            }
            Err(EndedBeforeLookup::Refused) => follow_stream(id, None, admission, shutdown).await,
        },
        SessionReadTool::Load => {
            let reply = match admitted::<LoadRequest>(read_as, call.arguments) {
                Ok((principal, request)) => {
                    let connection = reader(&principal);
                    let context = load_context(serving, application, &connection);
                    load(&context, &principal, request).await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<LoadResponse>(&id, reply).await
        }
        SessionReadTool::LoadQuery => {
            let reply = match admitted::<LoadQuery>(read_as, call.arguments) {
                Ok((principal, query)) => {
                    let connection = reader(&principal);
                    let context = load_context(serving, application, &connection);
                    load_query(&context, &principal, query).await
                }
                Err(ended) => GuardedReply::unfenced(targeted_ending(ended, machine_id)),
            };
            unary::<LoadResponse>(&id, reply).await
        }
    }
}

/// One reply as a JSON-RPC result, its bytes handed to the HTTP body through its guard: a fenced
/// reply only while the authority it was admitted under holds, else its refusal.
pub(super) async fn unary<Reply: Serialize>(
    id: &RequestId,
    reply: GuardedReply<Reply>,
) -> Response {
    let (release, body) = GuardedHttpRelease::channel(1);
    let _handed_over = release
        .send(reply, |reply| json_bytes(&result_message(id, reply)))
        .await;
    drop(release);
    response(body, "application/json")
}

/// An admitted follow and what its transport needs: the session it reads, for a cut-off's
/// ending, and the caller's byte budget.
struct FollowTransport {
    follow: ReadFollow,
    address: SessionReadAddress,
    max_bytes: usize,
}

fn ordinal_of(frame: &FollowFrame) -> FrameOrdinal {
    match frame {
        FollowFrame::Event { ordinal, .. }
        | FollowFrame::Baseline { ordinal, .. }
        | FollowFrame::OpenText { ordinal, .. }
        | FollowFrame::TextAddition { ordinal, .. }
        | FollowFrame::WaitingListChanged { ordinal }
        | FollowFrame::End { ordinal, .. } => *ordinal,
    }
}

/// The ending of a reader cut off at the transport because a frame passed its whole budget: the
/// same ending the follow's own queue sends a reader that passes its budget
/// (`CancelledOrTimedOut`), at the ordinal of the frame it never got, with the last position
/// it was given.
fn cut_off_past_budget(
    frame: &FollowFrame,
    address: &SessionReadAddress,
    last_delivered: Option<SessionPosition>,
) -> FollowFrame {
    FollowFrame::End {
        ordinal: ordinal_of(frame),
        end: FollowEnd::Ended {
            ending: AuthorizedSessionEnding::CancelledOrTimedOut {
                address: address.clone(),
            },
            last_position: last_delivered,
        },
    }
}

async fn follow_stream<Slot: Send + 'static>(
    id: RequestId,
    follow: Option<FollowTransport>,
    admission: Slot,
    shutdown: CancellationToken,
) -> Response {
    let Some(FollowTransport {
        mut follow,
        address,
        max_bytes,
    }) = follow
    else {
        let (release, body) = GuardedHttpRelease::channel(1);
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
    let (release, body) = GuardedHttpRelease::bounded_by_bytes(max_bytes);
    tokio::spawn(async move {
        let _admission = admission;
        let mut last_delivered = None;
        loop {
            // The next frame is taken only once the body has room for a frame of the whole
            // budget, so no taken frame waits outside the count. Until then frames wait in the
            // follow's own queue, which cuts a slow reader off at the same budget and never
            // holds up the writer or another reader.
            let frame = tokio::select! {
                frame = async {
                    release.room_for_a_frame().await;
                    follow.next_guarded_frame().await
                } => frame,
                () = release.reader_gone() => None,
                () = shutdown.cancelled() => None,
            };
            let Some(frame) = frame else { break };
            let (frame, guard) = frame.into_parts();
            let encode = |frame: &FollowFrame| follow_event(&id, frame);
            let end = matches!(frame, FollowFrame::End { .. });
            let bytes = encode(&frame);
            if !end && bytes.len() > max_bytes {
                // A data frame larger than the whole budget is never queued: the reader is cut
                // off instead, through the same barrier the frame would have passed. The end
                // frame that cuts it off is the stream's one terminator, sent whatever its size.
                let cut_off = encode(&cut_off_past_budget(&frame, &address, last_delivered));
                let _handed_over = release.hand_over(cut_off, guard, encode).await;
                break;
            }
            let position = match &frame {
                FollowFrame::Event { position, .. } => Some(position.clone()),
                _ => None,
            };
            let handed_over = release.hand_over(bytes, guard, encode).await;
            if handed_over == HandedOver::Reply && position.is_some() {
                last_delivered = position;
            }
            if end || handed_over != HandedOver::Reply {
                break;
            }
        }
    });
    response(body, "text/event-stream")
}

pub(super) fn response(body: Body, content_type: &'static str) -> Response {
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
                    schema::<FollowToolOutput<'static>>(),
                    "Watches one session: saved events after a place, then live ones, as SSE notifications; the end frame is the result. When the ticket cannot be checked now, the result is the machine-wide unavailable ending instead. Never creates or loads a session.",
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
pub(super) fn object_rooted(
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

pub(super) fn schema<Shape: schemars::JsonSchema>() -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(schemars::schema_for!(Shape)) {
        Ok(serde_json::Value::Object(fields)) => fields,
        _ => serde_json::Map::new(),
    }
}

#[cfg(test)]
#[path = "session_read_tools_test.rs"]
mod tests;
