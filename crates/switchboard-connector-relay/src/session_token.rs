//! The two credentials the relay handles, and the port that asks sign-in for the second.

use central_link_protocol::WorkLinkEnrollment;
use futures_util::future::BoxFuture;
use router_clock::ClockInstant;
use std::{fmt, time::Duration};
use switchboard_message_system::machine_token_port::{MachineTokenRefusal, MachineTokenVersion};
use url::Url;
use zeroize::Zeroizing;

use crate::ConnectorSession;

/// A credential in memory. `Debug` never shows it.
#[derive(Clone)]
pub struct TokenText(Zeroizing<String>);

impl TokenText {
    /// A credential is one line of visible ASCII, so it always fits an HTTP header.
    #[must_use]
    pub fn new(text: Zeroizing<String>) -> Option<Self> {
        (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_graphic())).then_some(Self(text))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TokenText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TokenText(<redacted>)")
    }
}

/// The token this Mac shows sign-in.
#[derive(Clone, Debug)]
pub struct MachineAccess {
    pub token: TokenText,
    pub version: MachineTokenVersion,
    pub usable_until: ClockInstant,
    pub sign_in_origin: Url,
}

/// The enrollment's one refresh owner hands out machine tokens.
pub trait MachineAccessTokens: Send + Sync {
    fn access<'a>(
        &'a self,
        enrollment: &'a WorkLinkEnrollment,
        newer_than: Option<MachineTokenVersion>,
    ) -> BoxFuture<'a, Result<MachineAccess, MachineTokenRefusal>>;
}

/// Sign-in's token for one session, as it arrived.
#[derive(Clone, Debug)]
pub struct MintedToken {
    pub token: TokenText,
    /// How long it lives from now, by sign-in's own clock.
    pub lifetime: Duration,
    pub portal_url: Url,
}

/// Every answer of sign-in that is not a token.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignInRefusal {
    MachineTokenInvalid,
    EnrollmentRefused,
    OrganizationRefused,
    /// 429, 503, or no answer. Sign-in's own waiting time when it named one.
    TryLater {
        retry_after: Option<Duration>,
    },
    /// Sign-in did not take the request's form. A fault of the Router or the deployment.
    RequestRefused {
        status: u16,
    },
    UnreadableAnswer,
}

/// Asks sign-in once for one session's connector token.
pub trait SessionConnectorTokens: Send + Sync {
    fn mint<'a>(
        &'a self,
        session: &'a ConnectorSession,
        access: &'a MachineAccess,
    ) -> BoxFuture<'a, Result<MintedToken, SignInRefusal>>;
}
