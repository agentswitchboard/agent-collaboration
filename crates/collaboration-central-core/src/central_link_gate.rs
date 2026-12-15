//! The request checks for Central's three WebSocket routes, run before any
//! organization is touched: by the Worker front door before a Durable Object
//! call, again inside the organization object, and by the native host.
//!
//! The person routes carry their bearer in `Sec-WebSocket-Protocol` as
//! `switchboard.v1, bearer.<jwt>`; the machine route keeps
//! `Authorization: Bearer`. The public entries verify the shaped bearer
//! before opening an organization.

use fleet_signin::person_proof::PersonClientType;

/// The only subprotocol a 101 names. The bearer entry is never echoed.
pub const LINK_SUBPROTOCOL: &str = "switchboard.v1";
const BEARER_SUBPROTOCOL_PREFIX: &str = "bearer.";

/// The deployment admits at most four exact browser origins on `/ws/web`.
pub const MAX_ALLOWED_WEB_ORIGINS: usize = 4;

/// One of Central's WebSocket routes under `/v1/organizations/{organization}`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralLinkRoute {
    /// `/ws/web`: a web app, from exactly one of the configured browser origins.
    Web,
    /// `/ws/cli`: the owner's command line, with no `Origin` at all.
    Cli,
    /// `/link`: an enrolled machine, with no `Origin` at all.
    Machine,
}

impl CentralLinkRoute {
    /// The client a person route admits; `None` for the machine route.
    #[must_use]
    pub const fn client_type(self) -> Option<PersonClientType> {
        match self {
            Self::Web => Some(PersonClientType::Web),
            Self::Cli => Some(PersonClientType::Cli),
            Self::Machine => None,
        }
    }

    /// Splits `/v1/organizations/{organization}/{route}` into the route and the
    /// organization segment, which the caller still has to decode.
    #[must_use]
    pub fn from_path(path: &str) -> Option<(Self, &str)> {
        let rest = path.strip_prefix("/v1/organizations/")?;
        [
            ("/ws/web", Self::Web),
            ("/ws/cli", Self::Cli),
            ("/link", Self::Machine),
        ]
        .into_iter()
        .find_map(|(suffix, route)| {
            rest.strip_suffix(suffix)
                .filter(|organization| !organization.is_empty() && !organization.contains('/'))
                .map(|organization| (route, organization))
        })
    }
}

/// What a host received for one upgrade request, every value of every
/// relevant header included. It holds the bearer, so it is never logged.
pub struct LinkUpgradeRequest<'a> {
    pub method_is_get: bool,
    /// The raw query after `?`, when the URL had one.
    pub query: Option<&'a str>,
    pub upgrade: &'a [&'a str],
    pub origin: &'a [&'a str],
    pub authorization: &'a [&'a str],
    pub dpop: &'a [&'a str],
    pub subprotocol: &'a [&'a str],
}

/// Why an upgrade is refused before any token is verified. Every refusal is
/// answered with an empty body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkGateRefusal {
    /// The URL carries a query string; no route takes one.
    QueryString,
    /// Not a `GET` with `Upgrade: websocket`.
    NotUpgrade,
    /// The `Origin` header does not satisfy the route's rule.
    Origin,
    /// The bearer is missing, ambiguous or carried the wrong way.
    Credential,
}

impl LinkGateRefusal {
    #[must_use]
    pub const fn status(self, route: CentralLinkRoute) -> u16 {
        match (self, route) {
            (Self::QueryString, _) => 400,
            (Self::NotUpgrade, CentralLinkRoute::Machine) => 426,
            (Self::NotUpgrade, CentralLinkRoute::Web | CentralLinkRoute::Cli) => 405,
            (Self::Origin, _) => 403,
            (Self::Credential, _) => 401,
        }
    }
}

/// Runs the route's checks in order (query, upgrade, `Origin`, credential
/// carriage) and returns the bearer to verify.
pub fn check_link_upgrade<'a>(
    route: CentralLinkRoute,
    request: &LinkUpgradeRequest<'a>,
    allowed_web_origin: &str,
) -> Result<&'a str, LinkGateRefusal> {
    if request.query.is_some_and(|query| !query.is_empty()) {
        return Err(LinkGateRefusal::QueryString);
    }
    if !request.method_is_get
        || !matches!(request.upgrade, [value] if value.eq_ignore_ascii_case("websocket"))
    {
        return Err(LinkGateRefusal::NotUpgrade);
    }
    let origin_admitted = match route {
        CentralLinkRoute::Web => parse_allowed_web_origins(allowed_web_origin)
            .is_some_and(|allowed| matches!(request.origin, [origin] if allowed.contains(origin))),
        CentralLinkRoute::Cli | CentralLinkRoute::Machine => request.origin.is_empty(),
    };
    if !origin_admitted {
        return Err(LinkGateRefusal::Origin);
    }
    match route {
        CentralLinkRoute::Web | CentralLinkRoute::Cli => {
            if !request.authorization.is_empty() || !request.dpop.is_empty() {
                return Err(LinkGateRefusal::Credential);
            }
            parse_link_subprotocols(request.subprotocol).ok_or(LinkGateRefusal::Credential)
        }
        CentralLinkRoute::Machine => {
            machine_bearer(request.authorization).ok_or(LinkGateRefusal::Credential)
        }
    }
}

/// Parse 1..=4 unique comma-separated canonical origins without trimming or
/// normalizing: a malformed entry invalidates the entire deployment list.
#[must_use]
pub fn parse_allowed_web_origins(value: &str) -> Option<Vec<&str>> {
    let mut origins = Vec::new();
    for origin in value.split(',') {
        if origins.len() == MAX_ALLOWED_WEB_ORIGINS
            || !is_canonical_web_origin(origin)
            || origins.contains(&origin)
        {
            return None;
        }
        origins.push(origin);
    }
    Some(origins)
}

/// The bearer from every `Sec-WebSocket-Protocol` value: exactly the two
/// entries `switchboard.v1` and `bearer.<jwt>`, in either order. Anything else,
/// including an empty entry or a repeated one, is ambiguous and refused.
#[must_use]
pub fn parse_link_subprotocols<'a>(values: &[&'a str]) -> Option<&'a str> {
    let mut entries = values
        .iter()
        .flat_map(|value| value.split(','))
        .map(|entry| entry.trim_matches([' ', '\t']));
    let (Some(first), Some(second), None) = (entries.next(), entries.next(), entries.next()) else {
        return None;
    };
    let bearer = match (first, second) {
        (LINK_SUBPROTOCOL, bearer) | (bearer, LINK_SUBPROTOCOL) => bearer,
        _ => return None,
    };
    bearer
        .strip_prefix(BEARER_SUBPROTOCOL_PREFIX)
        .filter(|token| is_compact_jwt_text(token))
}

/// A canonical browser origin: `https://host[:port]`, or `http://` for a
/// loopback host, exactly as the URL standard serializes it. A trailing `/`,
/// an uppercase host, a default port, user information and `null` are refused.
#[must_use]
pub fn is_canonical_web_origin(value: &str) -> bool {
    if value.contains('*') {
        return false;
    }
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    let secure = match url.scheme() {
        "https" => true,
        "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    };
    secure
        && url.username().is_empty()
        && url.password().is_none()
        && url.origin().ascii_serialization() == value
}

fn is_compact_jwt_text(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 16_384
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn machine_bearer<'a>(values: &[&'a str]) -> Option<&'a str> {
    let [value] = values else {
        return None;
    };
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer")
        && !token.is_empty()
        && !token
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte == b','))
    .then_some(token)
}

#[cfg(test)]
#[path = "central_link_gate_test.rs"]
mod tests;
