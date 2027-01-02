//! Public message tool inputs and results shared by the CLI, MCP, and application.
use std::{collections::BTreeMap, future::Future, pin::Pin};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use central_tool_port::{MessageCallerRefusal, MessageFrontRefusal, MessageWriteRefusal};
pub use workspace_ids::{
    AdmittedLocalSession, MachineId, MessageId, RequestId, SessionId, SessionRef,
};
pub use workspace_model::{
    PostText, Timestamp,
    central_mail::{MessageRecord, MessageStatus},
};
use workspace_model::{RefusalReason, central_mail::CentralMailRefusal};

mod message_tool_text;
pub use message_tool_text::{
    ADDRESS_FORMAT, MESSAGE_ADDRESS_DESCRIPTION, MESSAGE_CLI_HELP, MESSAGE_INBOX_DESCRIPTION,
    MESSAGE_SEND_DESCRIPTION, MESSAGE_STATUS_DESCRIPTION, SESSION_NOT_ADMITTED_NEXT_STEP,
    SESSION_NOT_ADMITTED_STATE, UNKNOWN_SESSION_ADMIT_NEXT_STEP, message_address_text,
    message_inbox_text, message_send_text, message_status_text,
};

/// A v0 caller report beside the semantic input, supplied by the MCP client or CLI.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageSendArguments {
    pub caller_session_id: Option<SessionId>,
    pub to: SessionRef,
    pub body: PostText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<RequestId>,
}

/// A caller asks the Router for its original direct write by request ID.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageStatusArguments {
    pub caller_session_id: Option<SessionId>,
    pub request_id: RequestId,
}

/// A caller asks the Router for its own direct-message address.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageAddressArguments {
    pub caller_session_id: Option<SessionId>,
}

/// The address the message system stamps as this caller's sender: the enrolled
/// machine id and the caller's session id.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageAddress {
    pub address: SessionRef,
}

/// The application returns one typed write outcome or one typed refusal to either transport.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "MessageToolResult_for_{Outcome}")]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum MessageToolResult<Outcome> {
    Returned(Outcome),
    Refused(MessageToolRefusal),
}

impl<Outcome> From<Result<Outcome, MessageToolRefusal>> for MessageToolResult<Outcome> {
    fn from(result: Result<Outcome, MessageToolRefusal>) -> Self {
        match result {
            Ok(outcome) => Self::Returned(outcome),
            Err(refusal) => Self::Refused(refusal),
        }
    }
}

/// A send outcome projected by the message unit after the Router attempts local admission.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MessageSendOutcome {
    InOutbox {
        request_id: RequestId,
        flush_at: Timestamp,
    },
    Answered {
        request_id: RequestId,
        message_id: MessageId,
    },
    Uncertain {
        request_id: RequestId,
    },
}

/// The message unit's sender-scoped observation of one original write.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum MessageWriteStatus {
    InOutbox {
        flush_at: Timestamp,
    },
    InFlight,
    Answered {
        message_id: MessageId,
        delivery: MessageDeliveryObservation,
    },
    Refused {
        reason: MessageWriteRefusal,
    },
    NotSent,
    NotConfirmed,
    NotFound,
    StatusUnavailable,
}

/// The separate sender-scoped delivery observation the message unit obtains from Central.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum MessageDeliveryObservation {
    Checked(MessageStatus),
    Detailed(workspace_model::message_wait::MessageStatusDetail),
    Unknown,
}

/// The application prepares this exact unstamped write for the message unit.
pub struct DirectMessageWrite {
    pub request_id: RequestId,
    pub to: SessionRef,
    pub body: PostText,
}

/// The message unit resolves a projected application operation through its front.
pub type MessageOperationFuture<'call, Outcome> =
    Pin<Box<dyn Future<Output = Result<Outcome, MessageToolRefusal>> + Send + 'call>>;

/// The message unit supplies these operations without exposing its queue and link types.
pub trait MessageUnitPort: Send + Sync {
    fn check_available(&self) -> Result<(), MessageToolRefusal> {
        Ok(())
    }

    fn submit<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome>;

    /// Submits a Router-authored direct message in `sender`'s name without active-caller
    /// admission and with `notify_sender = 0` so its outbox outcomes are logged rather than
    /// injected back into `sender`.
    fn submit_silent<'call>(
        &'call self,
        sender: &'call SessionRef,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        let _ = (sender, write);
        Box::pin(std::future::ready(Err(MessageToolRefusal::NoMessageLink)))
    }

    fn request_status<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: RequestId,
    ) -> MessageOperationFuture<'call, MessageWriteStatus>;

    fn read_inbox<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        read: MessageInboxRead,
    ) -> MessageOperationFuture<'call, MessageInboxPage>;
}

/// The message unit projects a definite custody submission refusal into this vocabulary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MessageSubmitRefusal {
    LinkBusy,
    SendWindowElapsed,
    RunNotRegistered,
    CentralUnavailable,
    SessionNotAdmitted,
    OutboxUnavailable,
    RequestIdConflict,
    UnstampedMessageRequired,
    TooLargeToSend,
    InvalidSendTime,
    UnmeasurableWrite,
    InvalidRequest,
}

/// A refusal produced at the Router's message door, application, or message unit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    content = "reason",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum MessageToolRefusal {
    InvalidAddress,
    /// The `to.machineId` is this Router's local serviceId, not an enrolled machine id.
    RouterServiceIdAddress,
    InvalidBody,
    InvalidRequestId,
    InvalidCaller,
    InvalidArguments,
    InvalidInboxLimit,
    InboxUnavailable,
    Caller(MessageCallerRefusal),
    NoMessageLink,
    Front(MessageFrontRefusal),
    Submission(MessageSubmitRefusal),
    Recorded(MessageWriteRefusal),
    RequestIdUnavailable,
    UnexpectedReply,
    ReadAnswerLost,
    TransportUnavailable,
}

pub const DEFAULT_INBOX_LIMIT: u16 = 20;
pub const MAX_INBOX_LIMIT: u16 = 100;

/// A CLI or MCP caller asks for their inbox. A direct message the caller
/// receives this way is Seen (messages/D11).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageInboxArguments {
    pub caller_session_id: Option<SessionId>,
    #[schemars(range(min = 1, max = 100))]
    pub limit: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The message unit returns the messages kept for the caller; a message whose
/// notice was refused is left out.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageInboxPage {
    pub messages: Vec<MessageRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub resolved_senders: BTreeMap<MessageId, workspace_model::ResolvedSender>,
}

/// A validated inbox read. Exact links carry the machine that issued them.
#[derive(Debug, Eq, PartialEq)]
pub enum MessageInboxRead {
    Recent {
        limit: u16,
    },
    Exact {
        message_id: MessageId,
        machine_id: Option<MachineId>,
    },
}

impl MessageInboxRead {
    pub fn from_arguments(limit: Option<u16>) -> Result<Self, MessageToolRefusal> {
        let limit = limit.unwrap_or(DEFAULT_INBOX_LIMIT);
        if !(1..=MAX_INBOX_LIMIT).contains(&limit) {
            return Err(MessageToolRefusal::InvalidInboxLimit);
        }
        Ok(Self::Recent { limit })
    }

    pub fn from_selection(
        limit: Option<u16>,
        message_id: Option<MessageId>,
        link: Option<&str>,
    ) -> Result<Self, MessageToolRefusal> {
        match (limit, message_id, link) {
            (limit, None, None) => Self::from_arguments(limit),
            (None, Some(message_id), None) => Ok(Self::Exact {
                message_id,
                machine_id: None,
            }),
            (None, None, Some(link)) => {
                let (machine, message) = link
                    .strip_prefix("router://")
                    .and_then(|link| link.split_once("/push/"))
                    .ok_or(MessageToolRefusal::InvalidArguments)?;
                Ok(Self::Exact {
                    machine_id: Some(
                        machine
                            .parse()
                            .map_err(|_| MessageToolRefusal::InvalidArguments)?,
                    ),
                    message_id: message
                        .parse()
                        .map_err(|_| MessageToolRefusal::InvalidArguments)?,
                })
            }
            (Some(_), Some(_) | None, Some(_))
            | (Some(_), Some(_), None)
            | (None, Some(_), Some(_)) => Err(MessageToolRefusal::InvalidArguments),
        }
    }
}

#[cfg(test)]
#[path = "message_tools_test.rs"]
mod tests;
