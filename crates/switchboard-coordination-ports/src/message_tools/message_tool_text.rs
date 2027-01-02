#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{
    CentralMailRefusal, MessageAddress, MessageCallerRefusal, MessageDeliveryObservation,
    MessageFrontRefusal, MessageInboxPage, MessageSendOutcome, MessageStatus, MessageSubmitRefusal,
    MessageToolRefusal, MessageToolResult, MessageWriteRefusal, MessageWriteStatus, RefusalReason,
};
use workspace_model::central_mail::{MessageBody, TimingRequirement};

pub const ADDRESS_FORMAT: &str = "Use --to '{\"machineId\":\"<enrolled machine id>\",\"sessionId\":\"<session id>\"}'. The recipient's `agent-collaboration whoami --json` prints it as dmAddress. A Router serviceId, an endpoint/session pair or a local SessionRef is not a message address.";
/// What a send addressed to this Router's own serviceId is told.
pub const ROUTER_SERVICE_ID_ADDRESS: &str = "This machineId is this Router's local serviceId, not a message address. Use the enrolled machine id: `agent-collaboration whoami --json` prints dmAddress.";
pub const MESSAGE_ADDRESS_DESCRIPTION: &str = "Shows the direct-message address of the calling session: this Mac's enrolled machineId and your session id, exactly as message_send stamps you as sender. Report your own harness session ID as callerSessionId.";
/// What a session without a Central registration on this Mac is told, before its next step.
pub const SESSION_NOT_ADMITTED_STATE: &str =
    "Session not admitted: this session is not registered with Central on this Mac";
/// The one command that registers an interactive session with Central.
pub const SESSION_NOT_ADMITTED_NEXT_STEP: &str = "In this directly opened chat run `codex-router session admit --wait --json` (or `codex-router session default-workspace show --json` if workspace selection is ambiguous) and ask the Mac owner to approve the Switchboard card.";
pub const UNKNOWN_SESSION_ADMIT_NEXT_STEP: &str = "Check SWITCHBOARD_SESSION_ID or CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID, ANTIGRAVITY_CONVERSATION_ID with `agent-collaboration whoami`. If this is a directly opened chat, run `codex-router session admit --wait --json` (or `codex-router session default-workspace show --json` if workspace selection is ambiguous).";
pub const MESSAGE_CLI_HELP: &str = "  message send --to PAIR_JSON --body TEXT [--request-id UUID] [--json]\n  message status --request-id UUID [--json]\n  message inbox [--limit N | --message-id UUID | --link ROUTER_LINK] [--json]\n";
pub const MESSAGE_SEND_DESCRIPTION: &str = "Sends one direct message to an exact machineId and sessionId. Report your own harness session ID as callerSessionId. An outbox receipt confirms this Mac kept the write for a scheduled send.";
pub const MESSAGE_STATUS_DESCRIPTION: &str = "Checks your original write by requestId. Report your own harness session ID as callerSessionId. A write accepted by central also shows the current delivery observation.";
pub const MESSAGE_INBOX_DESCRIPTION: &str = "Lists your current direct and wake messages newest first (20 by default), or retrieves one retained message by messageId or Router link. Use limit only for the recent page. Messages stay readable for 60 days, also when no notice reached your session in time; a message whose notice was refused is hidden. Reading a message tells its sender that it was seen. Report your own harness session ID as callerSessionId.";

/// The caller's address as compact JSON, ready to paste into `--to`, or the refusal.
pub fn message_address_text(result: &MessageToolResult<MessageAddress>) -> String {
    match result {
        MessageToolResult::Returned(MessageAddress { address }) => serde_json::to_string(address)
            .unwrap_or_else(|_| MessageToolRefusal::UnexpectedReply.to_string()),
        MessageToolResult::Refused(refusal) => refusal.to_string(),
    }
}

pub fn message_inbox_text(result: &MessageToolResult<MessageInboxPage>) -> String {
    let page = match result {
        MessageToolResult::Returned(page) => page,
        MessageToolResult::Refused(refusal) => return refusal.to_string(),
    };
    if page.messages.is_empty() {
        return "No current messages.".to_owned();
    }
    // Each body is printed exactly as sent, whitespace included; only the line
    // breaks between messages belong to the page.
    page.messages
        .iter()
        .filter_map(|message| {
            let sender = match page.resolved_senders.get(&message.message_id) {
                Some(workspace_model::ResolvedSender::Session { session, .. }) => format!(
                    "From: machineId {}, sessionId {}\n",
                    session.machine_id, session.session_id
                ),
                Some(
                    workspace_model::ResolvedSender::Person { .. }
                    | workspace_model::ResolvedSender::Central {},
                )
                | None => String::new(),
            };
            match &message.body {
                MessageBody::Direct { body, .. } => Some(format!(
                    "{} · {}\n{sender}{}",
                    message.created_at.to_rfc3339(),
                    message.message_id,
                    body.as_str()
                )),
                MessageBody::Wake { wake_id, text, .. } => Some(format!(
                    "{} · {} · wake {}\n{sender}{}",
                    message.created_at.to_rfc3339(),
                    message.message_id,
                    wake_id,
                    text.as_str()
                )),
                MessageBody::Notice { .. }
                | MessageBody::Automation { .. }
                | MessageBody::DeliveryOutcome { .. } => None,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn message_send_text(result: &MessageToolResult<MessageSendOutcome>) -> String {
    match result {
        MessageToolResult::Returned(MessageSendOutcome::InOutbox {
            request_id,
            flush_at,
        }) => {
            format!(
                "In outbox. Leaves at {}.\nRequest id {request_id}.",
                flush_at.to_rfc3339()
            )
        }
        MessageToolResult::Returned(MessageSendOutcome::Answered {
            request_id,
            message_id,
        }) => {
            format!("Accepted by central. Message id {message_id}.\nRequest id {request_id}.")
        }
        MessageToolResult::Returned(MessageSendOutcome::Uncertain { request_id }) => {
            format!("Write outcome uncertain. Check request id {request_id} before sending again.")
        }
        MessageToolResult::Refused(refusal) => refusal.to_string(),
    }
}

pub fn message_status_text(result: &MessageToolResult<MessageWriteStatus>) -> String {
    match result {
        MessageToolResult::Returned(status) => match status {
            MessageWriteStatus::InOutbox { flush_at } => {
                format!("In outbox. Leaves at {}.", flush_at.to_rfc3339())
            }
            MessageWriteStatus::InFlight => "Being sent to central. No answer yet.".into(),
            MessageWriteStatus::Answered {
                message_id,
                delivery,
            } => {
                format!(
                    "Accepted by central. Message id {message_id}.\n{}",
                    delivery_text(*delivery)
                )
            }
            MessageWriteStatus::Refused { reason } => {
                format!("Refused: {}.", write_refusal(reason))
            }
            MessageWriteStatus::NotSent => "Not sent: it did not leave this Mac within 15 minutes.".into(),
            MessageWriteStatus::NotConfirmed => "Not confirmed: it left this Mac but central did not confirm it within 15 minutes. It may have been delivered.".into(),
            MessageWriteStatus::NotFound => "Request not found.".into(),
            MessageWriteStatus::StatusUnavailable => "Status unavailable.".into(),
        },
        MessageToolResult::Refused(refusal) => refusal.to_string(),
    }
}

fn delivery_text(observation: MessageDeliveryObservation) -> String {
    match observation {
        MessageDeliveryObservation::Unknown => "Delivery not known yet.".to_owned(),
        MessageDeliveryObservation::Detailed(detail) => {
            let words = status_words(detail.status);
            let cutoff = detail.cutoff.format("%Y-%m-%d %H:%M UTC");
            let reason = detail
                .wait
                .map(|wait| format!(": {}", wait.reason.explanation()))
                .unwrap_or_default();
            match detail.status {
                MessageStatus::Delivered {
                    deadline_passed: true,
                    ..
                } => format!(
                    "{words} Not shown by {cutoff}{reason}. The message stays readable in the inbox."
                ),
                MessageStatus::Delivered {
                    deadline_passed: false,
                    ..
                } => format!(
                    "{words} Not shown yet{reason}. Still trying until {cutoff}; the message stays readable in the inbox."
                ),
                MessageStatus::Sent {
                    deadline_passed: true,
                } => format!("{words} Not delivered by {cutoff}."),
                MessageStatus::Sent {
                    deadline_passed: false,
                } => format!("{words} Still trying until {cutoff}."),
                MessageStatus::Seen { .. }
                | MessageStatus::Refused { .. }
                | MessageStatus::NotFound {} => words.to_owned(),
            }
        }
        // No cutoff came with this answer, so no time or duration is claimed.
        MessageDeliveryObservation::Checked(status) => {
            let words = status_words(status);
            match status {
                MessageStatus::Delivered {
                    deadline_passed: true,
                    ..
                } => format!(
                    "{words} The delivery window ended without confirmation; the message stays readable in the inbox."
                ),
                MessageStatus::Sent {
                    deadline_passed: true,
                } => format!("{words} The delivery window ended without confirmation."),
                MessageStatus::Delivered {
                    deadline_passed: false,
                    ..
                }
                | MessageStatus::Sent {
                    deadline_passed: false,
                }
                | MessageStatus::Seen { .. }
                | MessageStatus::Refused { .. }
                | MessageStatus::NotFound {} => words.to_owned(),
            }
        }
    }
}

fn status_words(status: MessageStatus) -> &'static str {
    match status {
        MessageStatus::Sent { .. } => {
            "Central has no delivery confirmation from the recipient's Mac."
        }
        MessageStatus::Delivered { .. } => "Delivered to the recipient's Mac.",
        MessageStatus::Seen { .. } => "Seen: the recipient session was told or has read it.",
        MessageStatus::Refused { reason } => match reason {
            workspace_model::central_mail::MessageRefusal::SessionClosed => {
                "Refused by the recipient's Mac: session closed."
            }
            workspace_model::central_mail::MessageRefusal::UnknownSession => {
                "Refused by the recipient's Mac: unknown session."
            }
            workspace_model::central_mail::MessageRefusal::AmbiguousSession => {
                "Refused by the recipient's Mac: two sessions match."
            }
            workspace_model::central_mail::MessageRefusal::CannotSteer => {
                "Refused by the recipient's Mac: the session was in a turn and its harness cannot take a message mid-turn, so nothing was kept. Send again after that turn ends; an idle session starts a turn with the notice."
            }
        },
        MessageStatus::NotFound {} => "Central has no record of this message.",
    }
}

impl std::error::Error for MessageToolRefusal {}

impl std::fmt::Display for MessageToolRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            Self::InvalidAddress => ADDRESS_FORMAT,
            Self::RouterServiceIdAddress => ROUTER_SERVICE_ID_ADDRESS,
            Self::InvalidBody => "Provide a valid nonempty message body.",
            Self::InvalidRequestId => "Use a canonical UUIDv7 request id.",
            Self::InvalidCaller => {
                "Provide a valid session id: set SWITCHBOARD_SESSION_ID (or one of CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID, ANTIGRAVITY_CONVERSATION_ID) and verify with `agent-collaboration whoami`."
            }
            Self::InvalidArguments => "Use the arguments listed for this message tool.",
            Self::InvalidInboxLimit => "Use an inbox limit between 1 and 100.",
            Self::InboxUnavailable => "This Mac could not read or update its inbox.",
            Self::RequestIdUnavailable => "This Mac could not create a request id.",
            Self::UnexpectedReply => "The message system returned an unexpected write result.",
            Self::ReadAnswerLost => "The message system lost its read answer.",
            Self::TransportUnavailable => "The Router's message tool reply is unavailable.",
            Self::NoMessageLink => "This Router has no message link.",
            Self::Caller(reason) => match reason {
                MessageCallerRefusal::CallerRequired => {
                    "Report your current session id: set SWITCHBOARD_SESSION_ID (or one of CODEX_THREAD_ID, CLAUDE_CODE_SESSION_ID, CURSOR_CONVERSATION_ID, ANTIGRAVITY_CONVERSATION_ID) and verify with `agent-collaboration whoami`."
                }
                MessageCallerRefusal::SessionClosed => {
                    "Calling session closed. Use an open session for this operation."
                }
                MessageCallerRefusal::UnknownSession => {
                    return write!(
                        formatter,
                        "No session on this Mac matches the reported id. {UNKNOWN_SESSION_ADMIT_NEXT_STEP}"
                    );
                }
                MessageCallerRefusal::AmbiguousSession => {
                    "Two sessions on this Mac match the reported id. Set SWITCHBOARD_SESSION_ID to a unique session id on this Mac and verify with `agent-collaboration whoami`."
                }
                MessageCallerRefusal::CouldNotTell => {
                    "This Mac could not verify that the reported session exists."
                }
            },
            Self::Front(reason) => match reason {
                MessageFrontRefusal::AwaitingFirstRead => "Waiting for the first enrollment check.",
                MessageFrontRefusal::NotEnrolled => "This Mac is not enrolled.",
                MessageFrontRefusal::EnrollmentEnded => "This Mac's enrollment ended.",
                MessageFrontRefusal::MetadataUnreadable => {
                    "This Mac's enrollment status could not be read."
                }
                MessageFrontRefusal::Starting => "The message system is starting.",
                MessageFrontRefusal::Restarting => {
                    "The message system is restarting. Try again when it is ready."
                }
                MessageFrontRefusal::EnrollmentMismatch => {
                    "This Mac is enrolled in another organization or sign-in deployment."
                }
                MessageFrontRefusal::ShuttingDown => "The message system is shutting down.",
                MessageFrontRefusal::CouldNotStart => "The message system could not start.",
            },
            Self::Submission(reason) => match reason {
                MessageSubmitRefusal::LinkBusy => {
                    "The Router link queue is full. Nothing was sent. Try again."
                }
                MessageSubmitRefusal::SendWindowElapsed => {
                    "The send window expired. Nothing was sent. Try again."
                }
                MessageSubmitRefusal::RunNotRegistered => {
                    "This Router run has not registered. Nothing was sent."
                }
                MessageSubmitRefusal::CentralUnavailable => "Central is unavailable.",
                MessageSubmitRefusal::SessionNotAdmitted => {
                    return write!(
                        formatter,
                        "{SESSION_NOT_ADMITTED_STATE}. {SESSION_NOT_ADMITTED_NEXT_STEP}"
                    );
                }
                MessageSubmitRefusal::OutboxUnavailable => {
                    "This Mac could not admit the write to its outbox."
                }
                MessageSubmitRefusal::RequestIdConflict => {
                    "This request id conflicts with a stored write."
                }
                MessageSubmitRefusal::UnstampedMessageRequired => {
                    "Send the recipient and body. The Router sets the send time."
                }
                MessageSubmitRefusal::TooLargeToSend => {
                    "The message is too large for the link. Shorten the body."
                }
                MessageSubmitRefusal::InvalidSendTime => {
                    "This Mac could not stamp the message time."
                }
                MessageSubmitRefusal::UnmeasurableWrite => {
                    "The Router could not measure the encoded message."
                }
                MessageSubmitRefusal::InvalidRequest => {
                    "The Router could not form a valid link request."
                }
            },
            Self::Recorded(reason) => {
                return write!(formatter, "Refused: {}.", write_refusal(reason));
            }
        };
        formatter.write_str(message)
    }
}

fn write_refusal(reason: &MessageWriteRefusal) -> &'static str {
    match reason {
        MessageWriteRefusal::RequestIdConflict => "this request id conflicts with a stored write",
        MessageWriteRefusal::CentralMail(reason) => match reason {
            CentralMailRefusal::NotSession => "Central requires a session caller",
            CentralMailRefusal::TimeOutOfRange { .. } => "Central rejected the write's time range",
            CentralMailRefusal::TimingViolation { requirement, .. } => match requirement {
                TimingRequirement::FiveMinuteGrid => "Central requires a five-minute mark",
                TimingRequirement::WithinSevenDays => "Central requires a time within seven days",
                TimingRequirement::FutureTime => "Central requires a future time",
            },
            CentralMailRefusal::Workspace(reason) => workspace_refusal(reason),
            CentralMailRefusal::UnknownSession { .. } => {
                "Central could not find the recipient session"
            }
            CentralMailRefusal::RecipientSessionClosed { .. } => "recipient session closed",
            CentralMailRefusal::RecipientSessionEnded { .. } => "the recipient session has ended",
            CentralMailRefusal::NoOccurrence => "Central found no occurrence for the schedule",
            CentralMailRefusal::InvalidInput { .. } => "Central rejected invalid mail input",
            CentralMailRefusal::WakeNotFound { .. } => "Central could not find the wake",
            CentralMailRefusal::WakeAlreadyFired { .. } => "the wake already fired",
            CentralMailRefusal::AutomationNotFound { .. } => {
                "Central could not find the automation"
            }
            CentralMailRefusal::AutomationAlreadyDone { .. } => {
                "the automation is already finished"
            }
        },
        MessageWriteRefusal::CentralWorkspace(reason) => workspace_refusal(reason),
    }
}

fn workspace_refusal(reason: &RefusalReason) -> &'static str {
    match reason {
        RefusalReason::DependencyNotFound { .. } => "Central could not find the dependency",
        RefusalReason::MachineRevoked => "Central did not admit this Mac's enrollment",
        RefusalReason::NoSessionSecret => "Central requires current session proof",
        RefusalReason::NoSuchSession => "Central could not find the caller's session",
        RefusalReason::SessionEnded => "the caller's session has ended",
        RefusalReason::WrongSessionSecret => "Central refused the caller's session proof",
        RefusalReason::RequestIdReused => {
            "Central found this request id used by another caller or operation"
        }
        RefusalReason::WorkspaceNotAllowed => "Central did not allow the workspace",
        RefusalReason::WorkspaceNameInUse { .. } => "the workspace name is already in use",
        RefusalReason::NotFound { .. } => "Central could not find the item",
        RefusalReason::NotLead { .. } => "only the project's lead may grant roles",
        RefusalReason::LeadRequired { .. } => "the project must retain its lead",
        RefusalReason::NotCreator { .. } => "only the thread's creator may change it",
        RefusalReason::ThreadResolved { .. } => "the thread is resolved",
        RefusalReason::NotParticipant { .. } => "the caller is not a thread participant",
        RefusalReason::NotMember { .. } => "the caller is not a current thread member",
        RefusalReason::WouldCycle { .. } => "the dependency would create a cycle",
        RefusalReason::CrossProject { .. } => "the dependency crosses projects",
        RefusalReason::DuplicateDependency { .. } => "the dependency already exists",
        RefusalReason::EmptyDescription => "a backlog description is required",
        RefusalReason::BacklogItemClosed { .. } => "the backlog item is closed",
        RefusalReason::SourceKindNotAllowed { .. } => "Central did not allow the source kind",
        RefusalReason::ChildrenNotClosed { .. } => "the item still has open children",
        RefusalReason::ParentClosed { .. } => "the parent is closed",
        RefusalReason::UnknownActor { .. } => "Central does not know the actor",
        RefusalReason::UnheldAddressee => "the addressed role has no holder",
        RefusalReason::InvalidInput { .. } => "Central rejected invalid workspace input",
        RefusalReason::OwnerDecisionNeedsPerson => "an owner decision needs a signed-in person",
        RefusalReason::OwnerDecisionSupersededOnlyByOwner { .. } => {
            "only an owner decision may supersede an owner decision"
        }
        RefusalReason::WorkLogEntryAlreadySuperseded { .. } => {
            "the work-log entry is already superseded"
        }
        RefusalReason::OutsideProject { .. } => "the item is not in this project",
    }
}
