//! Deployment trust shared by the native and Worker sign-in adapters.

use fleet_signin::person_proof::PersonClientType;

/// Hosts supply these settings explicitly when constructing an organization's
/// verifier. Transport addresses and the organization's clock belong to the host.
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInTrustSettings {
    pub issuer: String,
    /// Audience of organization stamps for this central deployment.
    pub audience: String,
    /// Audience of person tokens for central's admin surface.
    pub admin_audience: String,
    /// Audience of the person bearer for the web app's `/ws/web` socket.
    pub web_link_audience: String,
    /// Audience of the person bearer for the owner CLI's `/ws/cli` socket.
    pub cli_link_audience: String,
    /// 1..=4 unique comma-separated canonical browser origins for `/ws/web`,
    /// without whitespace. Independent of the issuer and `public_origin`.
    pub allowed_web_origin: String,
    /// Byte-exact audience of machine access tokens for this deployment.
    pub machine_audience: String,
    /// Central's external HTTPS origin, used for DPoP request targets.
    pub public_origin: String,
    pub jwks_url: String,
    /// The sign-in service's identity on records written for a person.
    /// Admin calls refuse when the deployment has not configured this identity.
    pub service_id: Option<message_board::ServiceId>,
}

impl SignInTrustSettings {
    /// The configured audience of the bearer for one client route.
    #[must_use]
    pub fn link_audience(&self, client: PersonClientType) -> &str {
        match client {
            PersonClientType::Web => &self.web_link_audience,
            PersonClientType::Cli | PersonClientType::TuiGateway => &self.cli_link_audience,
        }
    }

    /// Every audience names one token class; no two may be equal, so a token
    /// minted for one surface can never be accepted on another.
    #[must_use]
    pub fn audiences_are_distinct(&self) -> bool {
        let audiences: [&str; 7] = [
            fleet_signin::mcp_connect_grant_token::MCP_CONNECT_GRANT_AUDIENCE,
            fleet_signin::mcp_portal_token::MCP_PORTAL_TOKEN_AUDIENCE,
            &self.audience,
            &self.admin_audience,
            &self.machine_audience,
            &self.web_link_audience,
            &self.cli_link_audience,
        ];
        audiences.iter().all(|audience| !audience.is_empty())
            && audiences.iter().enumerate().all(|(index, audience)| {
                audiences
                    .iter()
                    .skip(index + 1)
                    .all(|other| other != audience)
            })
    }

    /// The deployment-level checks a host runs before it serves any link.
    #[must_use]
    pub fn link_trust_is_valid(&self) -> bool {
        self.machine_audience_is_valid()
            && self.audiences_are_distinct()
            && crate::central_link_gate::parse_allowed_web_origins(&self.allowed_web_origin)
                .is_some()
    }

    /// Validate D08's original address bytes; never rewrite the configured audience.
    #[must_use]
    pub fn machine_audience_is_valid(&self) -> bool {
        Self::is_valid_machine_audience(&self.machine_audience)
    }

    /// Check a host's configured machine audience without changing its bytes.
    #[must_use]
    pub fn is_valid_machine_audience(value: &str) -> bool {
        if value.is_empty()
            || value.len() > 2048
            || !value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        {
            return false;
        }
        let Some((scheme, address)) = value.split_once("://") else {
            return false;
        };
        if scheme != "https" && scheme != "http" {
            return false;
        }
        let (authority, path) = address
            .split_once('/')
            .map_or((address, ""), |(authority, path)| (authority, path));
        let (host, port) = if let Some(rest) = authority.strip_prefix("[::1]") {
            if rest.is_empty() {
                ("[::1]", None)
            } else if let Some(port) = rest.strip_prefix(':') {
                ("[::1]", Some(port))
            } else {
                return false;
            }
        } else {
            let (host, port) = authority
                .split_once(':')
                .map_or((authority, None), |(host, port)| (host, Some(port)));
            if host.is_empty()
                || !host.split('.').all(|label| {
                    let bytes = label.as_bytes();
                    !bytes.is_empty()
                        && bytes.len() <= 63
                        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                        && bytes.iter().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-'
                        })
                })
            {
                return false;
            }
            (host, port)
        };
        if port.is_some_and(|port| {
            port.starts_with('0')
                || port.len() > 5
                || !port.bytes().all(|byte| byte.is_ascii_digit())
                || port.parse::<u16>().ok().is_none_or(|port| port == 0)
        }) {
            return false;
        }
        if scheme == "http" && !["localhost", "127.0.0.1", "[::1]"].contains(&host) {
            return false;
        }
        let mut bytes = path.bytes();
        while let Some(byte) = bytes.next() {
            if byte == b'%' {
                if !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
                    || !bytes.next().is_some_and(|byte| byte.is_ascii_hexdigit())
                {
                    return false;
                }
            } else if !byte.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=:@/".contains(&byte) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "sign_in_trust_settings_test.rs"]
mod tests;
