//! The session command tools on `/mcp/session` (`mac-cutover/DEL-16`): the Router's command
//! owner's calls (`session-stream/DEL-15`, M19, M21) served as unary MCP tools beside the
//! session read tools: submit a command, the four steps of a staged prompt, the status question
//! and body range read, plus capabilities, start options and settings changes.
//!
//! They take the read tools' callers and nothing else. A workspace ticket, the local owner's
//! proof, or both are handed to the command owner as the verified principal, which decides by
//! itself whether that caller may drive or read the session (D43, R70). An agent's `Bearer`
//! session, no credential, a refused credential and malformed arguments all get the call's one
//! refusal before the command owner is asked; a ticket the authority cannot check now gets the
//! call's unavailable answer. Every answer is the call's own reply as the tool result's
//! structured content, as `application/json`.
//!
//! Body ranges and client tools pass the release barrier at HTTP hand-over.
//! Once the caller's authority no longer holds, the one refusal
//! goes instead. The other tools' answers are not held at hand-over: the command owner checks
//! authority at admission and again at each command's effect (R70), and the answer goes out as
//! that effect left it. Those answers can still carry session content: a pulled-back queue
//! entry returns the prompt's parts, its inline text and each kept body's preview and reference
//! (R67, R78), and a rename echoes the title.

use std::sync::Arc;
use switchboard_session_calls::session_account::{
    SessionAccountOptionsRequest, SessionAccountOptionsResponse, SessionAccountSwitchRequest,
    SessionAccountSwitchResponse,
};
use switchboard_session_calls::side_fork::{
    SideDisposeReply, SideDisposeRequest, SideForkReply, SideForkRequest, SideKeepReply,
    SideKeepRequest, SideStatusReply, SideStatusRequest,
};
use switchboard_session_calls::side_question::SideQuestionAction;
use switchboard_session_calls::side_question::{
    SideQuestionCancelRequest, SideQuestionReply, SideQuestionRequest, SideQuestionStatusRequest,
};
use switchboard_session_command_service::SideOperation;

use axum::{body::Body, response::Response};
use rmcp::model::{RequestId, Tool};
use serde::Serialize;
use switchboard_session_calls::session_client::{
    CapabilitiesRequest, ClientEnding, ClientReply, FilesFindRequest, FilesFindResponse,
    SessionCapabilities, SettingsChange, SettingsChangeRequest, StartOptions, StartOptionsRequest,
};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, BodyRangeResponse,
    CancelStageRequest, CommandRequest, CommandResponse, FinalizeStageRequest, MachineReadEnding,
    RequestStatusRequest, RequestStatusResponse, SessionCallResponse, SessionReadEnding,
    StageResponse, UnavailableReason,
};
use switchboard_session_command_service::SessionCommandService;
use switchboard_session_ports::{GuardedReply, SessionCommandPort, VerifiedReadPrincipal};
use workspace_ids::MachineId;

use super::session_read_tools::{
    EndedBeforeLookup, admitted, json_bytes, object_rooted, response, result_message, schema, unary,
};
use crate::session_read_admission::{ReadCaller, VerifiedHttpCaller};

/// The session command tools, each answering one [`SessionCommandPort`] call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionCommandTool {
    Submit,
    StageBegin,
    StageAppend,
    StageFinalize,
    StageCancel,
    Status,
    BodyRange,
    SideQuestion,
    SideQuestionCancel,
    SideQuestionStatus,
    SideFork,
    SideKeep,
    SideDispose,
    SideStatus,
    AccountOptions,
    AccountSwitch,
    Capabilities,
    ChangeSettings,
    FilesFind,
    StartOptions,
}

impl SessionCommandTool {
    pub(crate) const ALL: [Self; 20] = [
        Self::Submit,
        Self::StageBegin,
        Self::StageAppend,
        Self::StageFinalize,
        Self::StageCancel,
        Self::Status,
        Self::BodyRange,
        Self::SideQuestion,
        Self::SideQuestionCancel,
        Self::SideQuestionStatus,
        Self::SideFork,
        Self::SideKeep,
        Self::SideDispose,
        Self::SideStatus,
        Self::AccountOptions,
        Self::AccountSwitch,
        Self::Capabilities,
        Self::ChangeSettings,
        Self::FilesFind,
        Self::StartOptions,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Submit => "session_command_submit",
            Self::StageBegin => "session_command_stage_begin",
            Self::StageAppend => "session_command_stage_append",
            Self::StageFinalize => "session_command_stage_finalize",
            Self::StageCancel => "session_command_stage_cancel",
            Self::Status => "session_command_status",
            Self::FilesFind => "session_files_find",
            Self::StartOptions => "session_start_options",
            Self::ChangeSettings => "session_settings_change",
            Self::SideFork => "session_side_fork",
            Self::SideKeep => "session_side_keep",
            Self::SideDispose => "session_side_dispose",
            Self::SideStatus => "session_side_status",
            Self::SideQuestion => "session_side_question",
            Self::SideQuestionCancel => "session_side_question_cancel",
            Self::SideQuestionStatus => "session_side_question_status",
            Self::AccountOptions => "session_account_options",
            Self::AccountSwitch => "session_account_switch",
            Self::Capabilities => "session_capabilities",
            Self::BodyRange => "session_command_body_range",
        }
    }

    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }
}

/// One command tool call as it arrived.
pub(crate) struct CommandCall {
    pub(crate) id: RequestId,
    pub(crate) tool: SessionCommandTool,
    pub(crate) arguments: serde_json::Value,
}

/// Who a command call acts as: the verified principal of a read credential that was admitted.
/// The command owner, not this layer, decides what that principal may do with the session.
fn command_principal(
    caller: Option<&VerifiedHttpCaller>,
) -> Result<VerifiedReadPrincipal, EndedBeforeLookup> {
    match caller {
        Some(VerifiedHttpCaller::Reader(
            ReadCaller::PersonReadTicket(principal)
            | ReadCaller::LocalOwnerOnly(principal)
            | ReadCaller::LocalOwnerWithWorkspaceTicket(principal),
        )) => Ok(principal.clone()),
        Some(VerifiedHttpCaller::Reader(ReadCaller::AuthorityUnavailable)) => {
            Err(EndedBeforeLookup::Unavailable)
        }
        Some(
            VerifiedHttpCaller::Reader(ReadCaller::Refused)
            | VerifiedHttpCaller::Agent(_)
            | VerifiedHttpCaller::PendingAgent(_),
        )
        | None => Err(EndedBeforeLookup::Refused),
    }
}

fn client_ended<T>(ended: EndedBeforeLookup) -> GuardedReply<ClientReply<T>> {
    GuardedReply::unfenced(ClientReply::End(match ended {
        EndedBeforeLookup::Refused => ClientEnding::Refused,
        EndedBeforeLookup::Unavailable => ClientEnding::Unavailable {
            reason: UnavailableReason::AuthorityUnavailable,
        },
    }))
}

fn command_ended(ended: EndedBeforeLookup) -> CommandResponse {
    match ended {
        EndedBeforeLookup::Refused => CommandResponse::Refused,
        EndedBeforeLookup::Unavailable => CommandResponse::Unavailable {
            reason: UnavailableReason::AuthorityUnavailable,
        },
    }
}

fn stage_ended(ended: EndedBeforeLookup) -> StageResponse {
    StageResponse::Command {
        response: command_ended(ended),
    }
}

fn status_ended(ended: EndedBeforeLookup) -> RequestStatusResponse {
    match ended {
        EndedBeforeLookup::Refused => RequestStatusResponse::Refused,
        EndedBeforeLookup::Unavailable => RequestStatusResponse::Unavailable {
            reason: UnavailableReason::AuthorityUnavailable,
        },
    }
}

/// A body range read that ended before the session was looked up, as the read tools end one:
/// the one refusal, or the machine-wide unavailable ending.
fn body_range_ended(ended: EndedBeforeLookup, machine_id: &MachineId) -> BodyRangeResponse {
    match ended {
        EndedBeforeLookup::Refused => SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused,
        },
        EndedBeforeLookup::Unavailable => SessionCallResponse::PreTargetEnding {
            ending: MachineReadEnding::Unavailable {
                machine_id: machine_id.clone(),
                reason: UnavailableReason::AuthorityUnavailable,
            },
        },
    }
}

/// Answers one command tool call through `commands`, acting as `caller`. `machine_id` names
/// this Router in a machine-wide ending.
pub(crate) async fn answer_command(
    commands: &SessionCommandService,
    machine_id: &MachineId,
    call: CommandCall,
    caller: Option<&VerifiedHttpCaller>,
) -> Response {
    let principal = command_principal(caller);
    let id = call.id;
    let arguments = call.arguments;
    match call.tool {
        SessionCommandTool::FilesFind => {
            let reply = match admitted::<FilesFindRequest>(principal, arguments) {
                Ok((principal, request)) => commands.find_files(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::StartOptions => {
            let reply = match admitted::<StartOptionsRequest>(principal, arguments) {
                Ok((principal, request)) => commands.start_options(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::ChangeSettings => {
            let reply = match admitted::<SettingsChangeRequest>(principal, arguments) {
                Ok((principal, request)) => commands.change_settings(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideFork => {
            let reply = match admitted::<SideForkRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_session(&principal, SideOperation::Fork(request))
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideKeep => {
            let reply = match admitted::<SideKeepRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_session(&principal, SideOperation::Keep(request))
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideDispose => {
            let reply = match admitted::<SideDisposeRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_session(&principal, SideOperation::Dispose(request))
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideStatus => {
            let reply = match admitted::<SideStatusRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_session(&principal, SideOperation::Status(request))
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideQuestion => {
            let reply = match admitted::<SideQuestionRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_question(
                            &principal,
                            request.address,
                            request.read_version,
                            request.request_id,
                            SideQuestionAction::Ask(request.question),
                        )
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideQuestionCancel => {
            let reply = match admitted::<SideQuestionCancelRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_question(
                            &principal,
                            request.address,
                            request.read_version,
                            request.request_id,
                            SideQuestionAction::Cancel,
                        )
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::SideQuestionStatus => {
            let reply = match admitted::<SideQuestionStatusRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands
                        .side_question(
                            &principal,
                            request.address,
                            request.read_version,
                            request.request_id,
                            SideQuestionAction::Status,
                        )
                        .await
                }
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::AccountOptions => {
            let reply = match admitted::<SessionAccountOptionsRequest>(principal, arguments) {
                Ok((principal, request)) => commands.account_options(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::AccountSwitch => {
            let reply = match admitted::<SessionAccountSwitchRequest>(principal, arguments) {
                Ok((principal, request)) => commands.switch_account(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::Capabilities => {
            let reply = match admitted::<CapabilitiesRequest>(principal, arguments) {
                Ok((principal, request)) => commands.capabilities(&principal, request).await,
                Err(ended) => client_ended(ended),
            };
            unary(&id, reply).await
        }
        SessionCommandTool::Submit => {
            let reply = match admitted::<CommandRequest>(principal, arguments) {
                Ok((principal, request)) => commands.submit_command(&principal, request).await,
                Err(ended) => command_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::StageBegin => {
            let reply = match admitted::<BeginStageRequest>(principal, arguments) {
                Ok((principal, request)) => commands.begin_stage(&principal, request).await,
                Err(ended) => stage_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::StageAppend => {
            let reply = match admitted::<AppendStagePieceRequest>(principal, arguments) {
                Ok((principal, request)) => commands.append_stage_piece(&principal, request).await,
                Err(ended) => stage_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::StageFinalize => {
            let reply = match admitted::<FinalizeStageRequest>(principal, arguments) {
                Ok((principal, request)) => commands.finalize_stage(&principal, request).await,
                Err(ended) => command_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::StageCancel => {
            let reply = match admitted::<CancelStageRequest>(principal, arguments) {
                Ok((principal, request)) => commands.cancel_stage(&principal, request).await,
                Err(ended) => stage_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::Status => {
            let reply = match admitted::<RequestStatusRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands.query_request_status(&principal, request).await
                }
                Err(ended) => status_ended(ended),
            };
            json_reply(&id, &reply)
        }
        SessionCommandTool::BodyRange => {
            let reply = match admitted::<BodyRangeRequest>(principal, arguments) {
                Ok((principal, request)) => {
                    commands.read_body_range_guarded(&principal, request).await
                }
                Err(ended) => GuardedReply::unfenced(body_range_ended(ended, machine_id)),
            };
            unary(&id, reply).await
        }
    }
}

/// One JSON-RPC result carrying `reply` as structured content, the way the unary read tools
/// answer.
fn json_reply(id: &RequestId, reply: &impl Serialize) -> Response {
    response(
        Body::from(json_bytes(&result_message(id, reply))),
        "application/json",
    )
}

/// The command tools `/mcp/session` lists, each taking its request object as its arguments and
/// answering its reply as structured content.
pub(crate) fn command_tool_catalog() -> Vec<Tool> {
    SessionCommandTool::ALL
        .into_iter()
        .map(|tool| {
            let (input, output, description) = match tool {
                SessionCommandTool::FilesFind => (
                    schema::<FilesFindRequest>(),schema::<FilesFindResponse>(),
                    "Finds matching relative paths under the session working folder.",
                ),
                SessionCommandTool::StartOptions => (
                    schema::<StartOptionsRequest>(),schema::<ClientReply<StartOptions>>(),
                    "Lists this Mac’s startable agents and recent workspace folders.",
                ),
                SessionCommandTool::ChangeSettings => (
                    schema::<SettingsChangeRequest>(),schema::<ClientReply<SettingsChange>>(),
                    "Changes model, effort and mode in order until the first refusal.",
                ),
                SessionCommandTool::SideFork => (schema::<SideForkRequest>(),schema::<ClientReply<SideForkReply>>(),"Open a private temporary fork of this chat."),
                SessionCommandTool::SideKeep => (schema::<SideKeepRequest>(),schema::<ClientReply<SideKeepReply>>(),"Keep the private fork at its current address."),
                SessionCommandTool::SideDispose => (schema::<SideDisposeRequest>(),schema::<ClientReply<SideDisposeReply>>(),"End the private fork unless it was kept."),
                SessionCommandTool::SideStatus => (schema::<SideStatusRequest>(),schema::<ClientReply<SideStatusReply>>(),"Recover the outcome of a side chat request by ID."),
                SessionCommandTool::SideQuestion => (
                    schema::<SideQuestionRequest>(),
                    schema::<ClientReply<SideQuestionReply>>(),
                    "Asks one inline question in a disposable fork.",
                ),
                SessionCommandTool::SideQuestionCancel => (
                    schema::<SideQuestionCancelRequest>(),
                    schema::<ClientReply<SideQuestionReply>>(),
                    "Cancels one inline question by request id.",
                ),
                SessionCommandTool::SideQuestionStatus => (
                    schema::<SideQuestionStatusRequest>(),
                    schema::<ClientReply<SideQuestionReply>>(),
                    "Reads the current or retained result of an inline question.",
                ),
                SessionCommandTool::AccountOptions => (
                    schema::<SessionAccountOptionsRequest>(), schema::<SessionAccountOptionsResponse>(),
                    "Lists the accounts and quota available for this session. Requires readVersion 3.",
                ),
                SessionCommandTool::AccountSwitch => (
                    schema::<SessionAccountSwitchRequest>(), schema::<SessionAccountSwitchResponse>(),
                    "Switches this session to the selected account at the requested turn boundary. Requires readVersion 3 and a UUIDv7 requestId.",
                ),
                SessionCommandTool::Capabilities => (
                    schema::<CapabilitiesRequest>(),schema::<ClientReply<SessionCapabilities>>(),
                    "Reads the session's working folder, agent choices, skills, commands and permitted actions.",
                ),
                SessionCommandTool::Submit => (
                    schema::<CommandRequest>(),
                    schema::<CommandResponse>(),
                    "Sends one command to a session under the sender's request id: a prompt, steer, queue change, interrupt, rename or fork. A repeat of the same request returns its saved answer and never acts twice.",
                ),
                SessionCommandTool::StageBegin => (
                    schema::<BeginStageRequest>(),
                    schema::<StageResponse>(),
                    "Begins a prompt too large for one command, sent in pieces. Staging is never received: nothing is in the session until finalize.",
                ),
                SessionCommandTool::StageAppend => (
                    schema::<AppendStagePieceRequest>(),
                    schema::<StageResponse>(),
                    "Adds one piece of a staged prompt at its exact byte offset.",
                ),
                SessionCommandTool::StageFinalize => (
                    schema::<FinalizeStageRequest>(),
                    schema::<CommandResponse>(),
                    "Finishes a staged prompt: verifies its length and hash, saves its body and decides it as one command.",
                ),
                SessionCommandTool::StageCancel => (
                    schema::<CancelStageRequest>(),
                    schema::<StageResponse>(),
                    "Gives a staged prompt up; it can never be admitted later.",
                ),
                SessionCommandTool::Status => (
                    schema::<RequestStatusRequest>(),
                    schema::<RequestStatusResponse>(),
                    "Answers what happened to one of the caller's requests. Never starts, queues, resumes or sends anything.",
                ),
                SessionCommandTool::BodyRange => (
                    schema::<BodyRangeRequest>(),
                    schema::<BodyRangeResponse>(),
                    "Reads a bounded range of a prompt body kept by reference, for a caller who may read the session.",
                ),
            };
            let mut definition = Tool::new(tool.name(), description, Arc::new(input));
            definition.output_schema = Some(Arc::new(object_rooted(output)));
            definition
        })
        .collect()
}

#[cfg(test)]
#[path = "session_command_tools_test.rs"]
mod tests;
