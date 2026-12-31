//! Who an MCP call without a credential says it is, and whether this Mac believes it.
//!
//! A chat its owner opened directly has no Hop 1 token its MCP client could send. On a
//! listener for this Mac, such a chat is believed when it names itself and is admitted here.
//! Everyone else stays unproven, and the checks in [`super::caller_auth`] answer them.

use collaboration_client::ConversationActor;
use collaboration_contracts::{McpAuthenticatedCaller, SessionMcpTokenAuthenticator};
use collaboration_protocol::{McpEndpoint, ProviderIdentity, SessionId, SessionRef};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::caller_auth::{conversation_actor_session, is_owner_socket_keep_warm_tool};
use crate::{collaboration_api_router::ListenerTrust, session_read_admission::VerifiedHttpCaller};

/// The argument in which a tool names the session that calls it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CallerArgument {
    /// `callerSessionId`: the session ID alone.
    SessionId,
    /// A [`ConversationActor`] at this path of argument names.
    ConversationActor(&'static [&'static str]),
    /// A [`ProviderIdentity`] at this path of argument names.
    ProviderIdentity(&'static [&'static str]),
}

/// The argument in which `tool` names its caller; `None` for a tool that names none, and for
/// the owner's keep-warm tools, which answer only on the owner's socket.
pub(super) fn caller_argument(endpoint: McpEndpoint, tool: &str) -> Option<CallerArgument> {
    match endpoint {
        McpEndpoint::Coordination | McpEndpoint::Workspace => {
            (!is_owner_socket_keep_warm_tool(tool)).then_some(CallerArgument::SessionId)
        }
        McpEndpoint::Session => match tool {
            "workspace_sessions_list" => Some(CallerArgument::SessionId),
            "conversation_create" => Some(CallerArgument::ConversationActor(&["createdBy"])),
            "conversation_create_and_prompt" => {
                Some(CallerArgument::ConversationActor(&["create", "createdBy"]))
            }
            "conversation_prompt" | "conversation_cancel" => {
                Some(CallerArgument::ConversationActor(&["requestedBy"]))
            }
            "conversation_load"
            | "conversation_resume"
            | "conversation_close"
            | "conversation_reopen" => Some(CallerArgument::ProviderIdentity(&["requestedBy"])),
            "conversation_settings_set" | "conversation_settings_accept" => {
                Some(CallerArgument::ProviderIdentity(&["actor"]))
            }
            _ => None,
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum UnprovenToolHandling {
    Allowed,
    DecidedByTool,
    Refused,
}

/// Diagnostic baseline for a call without a verified session or an admitted chat match.
pub(super) fn unproven_tool_handling(endpoint: McpEndpoint, tool: &str) -> UnprovenToolHandling {
    match endpoint {
        McpEndpoint::Coordination if matches!(tool, "message_address" | "message_inbox") => {
            UnprovenToolHandling::DecidedByTool
        }
        McpEndpoint::Coordination | McpEndpoint::Workspace => UnprovenToolHandling::Refused,
        McpEndpoint::Session => match tool {
            "workspace_sessions_list"
            | "conversation_create"
            | "conversation_create_and_prompt"
            | "conversation_close"
            | "conversation_reopen"
            | "conversation_settings_set"
            | "conversation_settings_accept" => UnprovenToolHandling::Refused,
            _ => UnprovenToolHandling::Allowed,
        },
    }
}

impl CallerArgument {
    /// Read only the claimed session for comparison, without granting it any rights.
    pub(super) fn claimed_session(self, arguments: &Map<String, Value>) -> Option<SessionId> {
        match self {
            Self::SessionId => read_argument(arguments, &["callerSessionId"]),
            Self::ConversationActor(path) => Some(
                conversation_actor_session(&read_argument::<ConversationActor>(arguments, path)?)?
                    .session_id,
            ),
            Self::ProviderIdentity(path) => Some(
                read_argument::<ProviderIdentity>(arguments, path)?
                    .session()?
                    .session_id
                    .clone(),
            ),
        }
    }

    /// The admitted chat this argument names. A structured value must equal the chat's whole
    /// `SessionRef`; a person is never taken for a chat.
    fn admitted_chat(
        self,
        arguments: &Map<String, Value>,
        admitted: &dyn SessionMcpTokenAuthenticator,
    ) -> Option<SessionRef> {
        let named = match self {
            Self::SessionId => {
                let session_id: SessionId = read_argument(arguments, &["callerSessionId"])?;
                return admitted.admitted_interactive_session(&session_id);
            }
            Self::ConversationActor(path) => {
                conversation_actor_session(&read_argument::<ConversationActor>(arguments, path)?)?
            }
            Self::ProviderIdentity(path) => read_argument::<ProviderIdentity>(arguments, path)?
                .session()?
                .clone(),
        };
        admitted
            .admitted_interactive_session(&named.session_id)
            .filter(|chat| *chat == named)
    }
}

/// The value at `path`, if it reads as `TValue`. An unreadable value names nobody; the tool
/// itself refuses it.
fn read_argument<TValue: DeserializeOwned>(
    arguments: &Map<String, Value>,
    path: &[&str],
) -> Option<TValue> {
    let (first, rest) = path.split_first()?;
    let value = rest
        .iter()
        .try_fold(arguments.get(*first)?, |value, name| value.get(name))?;
    serde_json::from_value(value.clone()).ok()
}

/// Decides who calls, once for the whole call: the session of a valid header; otherwise an
/// admitted chat that names itself on a listener that trusts this Mac's chats; otherwise
/// nobody proven. The answer replaces the caller in the request, because the tools' handlers
/// read it again. A call without HTTP parts has no listener to trust.
pub(super) fn resolve_named_caller(
    verified: McpAuthenticatedCaller,
    trust: ListenerTrust,
    argument: Option<CallerArgument>,
    arguments: Option<&Map<String, Value>>,
    admitted: Option<&dyn SessionMcpTokenAuthenticator>,
    request: Option<&mut http::request::Parts>,
) -> McpAuthenticatedCaller {
    if verified != McpAuthenticatedCaller::Unproven || !trust.believes_admitted_chats() {
        return verified;
    }
    let (Some(argument), Some(arguments), Some(admitted), Some(request)) =
        (argument, arguments, admitted, request)
    else {
        return verified;
    };
    let Some(chat) = argument.admitted_chat(arguments, admitted) else {
        return verified;
    };
    let caller = McpAuthenticatedCaller::Session(chat);
    request
        .extensions
        .insert(VerifiedHttpCaller::Agent(caller.clone()));
    caller
}

#[cfg(test)]
#[path = "named_caller_test.rs"]
mod tests;
