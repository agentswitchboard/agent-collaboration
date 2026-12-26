//! What the agent reads when its call did not reach a tool, or when nobody knows whether it
//! did: why, and what to do (D205).

use serde_json::{Map, Value, json};
use std::time::Duration;
use switchboard_message_system::machine_token_port::MachineTokenRefusal;

use crate::{
    ProgramRequest, SessionUnavailable, SignInRefusal,
    token_cache::{DEFAULT_RETRY, LONGEST_RETRY, TokenUnavailable},
    tool_catalog::response,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CallFailure {
    /// The program's session was given up before it had an id.
    SessionRefused,
    Session(SessionUnavailable),
    Token(TokenUnavailable),
    PortalUnreachable {
        retry_after: Duration,
    },
    PortalRefusedForm {
        status: u16,
    },
    NotPermitted,
    OutcomeUnknown,
}

const OWNER_ENROLLS: &str =
    "Tell the person: this Mac has to be enrolled with `codex-router enroll`.";

impl CallFailure {
    pub(crate) fn answer(self, request: &ProgramRequest) -> Map<String, Value> {
        response(json!({
            "content": [{ "type": "text", "text": self.sentence(&tool_named(request)) }],
            "isError": true,
        }))
    }

    fn sentence(self, tool: &str) -> String {
        let (why, what_to_do) = match self {
            Self::OutcomeUnknown => {
                return format!(
                    "It is not known whether {tool} ran: the call was sent to the workspace's connectors and no usable answer came back. The Router does not send it again. Before you repeat it, check with a reading tool of the same connector whether its effect is there; if you cannot check, ask the person."
                );
            }
            Self::SessionRefused => (
                "the Router ended this session's start before it was finished".to_owned(),
                "Do not repeat the call from this session.".to_owned(),
            ),
            Self::Session(reason) => session_sentence(reason),
            Self::Token(reason) => token_sentence(reason),
            Self::PortalUnreachable { retry_after } => (
                format!(
                    "the workspace's connector service cannot be reached; {}",
                    how_often(retry_after)
                ),
                try_again_in(retry_after),
            ),
            Self::PortalRefusedForm { status } => (
                format!(
                    "the workspace's connector service refused the request itself (HTTP {status})"
                ),
                "Repeating it does not help. Tell the person; the Router or the service has a fault."
                    .to_owned(),
            ),
            Self::NotPermitted => (
                "this session is not permitted to use the connectors of this workspace; a new token was refused too"
                    .to_owned(),
                "Repeating it does not help. Ask the person to check in Switchboard that this session is active and that this Mac may enter the workspace."
                    .to_owned(),
            ),
        };
        format!("{tool} was not run: {why}. {what_to_do}")
    }
}

/// `call_tool` names the tool it calls in its arguments; that name tells the agent more.
fn tool_named(request: &ProgramRequest) -> String {
    let named = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let called = named(request.params.get("name"));
    let inner = named(request.params.get("arguments").and_then(|a| a.get("name")));
    match (called, inner) {
        (Some(called), Some(inner)) if called == "call_tool" => inner,
        (Some(called), _) => called,
        (None, _) => "the tool".to_owned(),
    }
}

fn session_sentence(reason: SessionUnavailable) -> (String, String) {
    let (why, what_to_do) = match reason {
        SessionUnavailable::MacNotEnrolled => ("this Mac is not enrolled", OWNER_ENROLLS),
        SessionUnavailable::EnrollmentEnded => ("this Mac's enrollment has ended", OWNER_ENROLLS),
        SessionUnavailable::NotRegistered => (
            "this session is not registered with Switchboard yet",
            "Nothing was sent. Try again in some seconds.",
        ),
        SessionUnavailable::SessionEnded => (
            "Switchboard has ended this session",
            "Repeating it does not help. Tell the person that the work needs a new session.",
        ),
        SessionUnavailable::EarlierEnrollment => (
            "this session belongs to an earlier enrollment of this Mac",
            "Repeating it does not help. Tell the person that the work needs a new session.",
        ),
        SessionUnavailable::CentralNotConnected => (
            "this Mac has no connection to Switchboard now",
            "Nothing was sent. The Router connects again by itself; try again in a minute.",
        ),
        SessionUnavailable::RouterStopping => (
            "the Router is stopping",
            "Nothing was sent. Try again after its restart.",
        ),
        SessionUnavailable::StoreUnreadable => (
            "the Router cannot read this session's registration",
            "Nothing was sent. Try again once; if it stays, tell the person.",
        ),
    };
    (why.to_owned(), what_to_do.to_owned())
}

fn token_sentence(reason: TokenUnavailable) -> (String, String) {
    let sign_in_down = |retry_after: Duration| {
        (
            format!(
                "sign-in cannot be reached or is busy; {}",
                how_often(retry_after)
            ),
            try_again_in(retry_after),
        )
    };
    let (why, what_to_do) = match reason {
        TokenUnavailable::SignIn(SignInRefusal::TryLater { retry_after }) => {
            return sign_in_down(retry_after.unwrap_or(DEFAULT_RETRY));
        }
        TokenUnavailable::MachineToken(MachineTokenRefusal::SignInUnavailable { retry_after }) => {
            return sign_in_down(retry_after);
        }
        TokenUnavailable::SignIn(SignInRefusal::RequestRefused { status }) => {
            return (
                format!("sign-in refused the Router's request itself (HTTP {status})"),
                "Repeating it does not help. Tell the person; the Router or sign-in has a fault."
                    .to_owned(),
            );
        }
        TokenUnavailable::SignIn(SignInRefusal::UnreadableAnswer) => (
            "sign-in gave an answer the Router cannot read",
            "Try again once; if it stays, tell the person.",
        ),
        TokenUnavailable::SignIn(
            SignInRefusal::EnrollmentRefused | SignInRefusal::MachineTokenInvalid,
        ) => (
            "sign-in no longer accepts this Mac's enrollment",
            OWNER_ENROLLS,
        ),
        TokenUnavailable::MachineToken(MachineTokenRefusal::EnrollmentEnded) => {
            ("this Mac's enrollment has ended", OWNER_ENROLLS)
        }
        TokenUnavailable::SignIn(SignInRefusal::OrganizationRefused) => (
            "sign-in refused the organization of this Mac's enrollment",
            "Repeating it does not help. Ask the person to check this Mac's organization in Switchboard.",
        ),
        TokenUnavailable::MachineToken(MachineTokenRefusal::EnrollmentChanged)
        | TokenUnavailable::Abandoned => (
            "this Mac's enrollment or this session's registration changed during the call",
            "Nothing was sent. Try again.",
        ),
        TokenUnavailable::MachineToken(MachineTokenRefusal::RouterFault) => (
            "the Router cannot use this Mac's enrollment now",
            "Nothing was sent. Try again in a minute; if it stays, tell the person.",
        ),
        TokenUnavailable::PortalAddressRefused => (
            "sign-in named another address for the workspace's connectors than before, and the Router sends no token there",
            "Repeating it does not help. Tell the person; if the address was changed on purpose, the Router has to be restarted.",
        ),
    };
    (why.to_owned(), what_to_do.to_owned())
}

/// A wait longer than the Router makes ends the call at once.
fn how_often(wait: Duration) -> &'static str {
    if wait > LONGEST_RETRY {
        "it asked for a longer wait than the Router makes by itself"
    } else {
        "the Router waited and tried again five times"
    }
}

fn try_again_in(wait: Duration) -> String {
    format!(
        "Nothing was sent. Try again in {} seconds.",
        wait.as_secs().max(1)
    )
}
