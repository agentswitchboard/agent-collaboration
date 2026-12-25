use std::path::Path;

use fleet_identity_protocol::OrganizationId;
use serde::Deserialize;
use url::{Host, Url};

use crate::FleetTargetError;

/// The fields the workspace command uses from the Node owner CLI's existing target.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FleetTargetDocument {
    issuer: String,
    organization_id: OrganizationId,
    central_admin_audience: Option<String>,
    central_public_origin: Option<String>,
    owner_fleet_cli_client_id: Option<String>,
}

pub struct FleetTarget {
    // The Keychain account uses the target's original spelling, including a trailing slash.
    #[cfg(target_os = "macos")]
    issuer_name: String,
    issuer_url: Url,
    organization: OrganizationId,
    admin_audience: String,
    central_public_origin: Url,
    client_id: String,
}

impl FleetTarget {
    pub fn read(path: &Path) -> Result<Self, FleetTargetError> {
        let bytes = std::fs::read(path).map_err(|_| FleetTargetError::Read)?;
        Self::from_json(&bytes)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, FleetTargetError> {
        let document: FleetTargetDocument =
            serde_json::from_slice(bytes).map_err(|_| FleetTargetError::InvalidDocument)?;
        let issuer_url =
            Url::parse(&document.issuer).map_err(|_| FleetTargetError::InvalidIssuer)?;
        if issuer_url.scheme() != "https"
            || issuer_url.host().is_none()
            || !issuer_url.username().is_empty()
            || issuer_url.password().is_some()
            || issuer_url.query().is_some()
            || issuer_url.fragment().is_some()
        {
            return Err(FleetTargetError::InvalidIssuer);
        }
        let admin_audience = document
            .central_admin_audience
            .filter(|audience| Url::parse(audience).is_ok())
            .ok_or(FleetTargetError::MissingFleetSettings)?;
        let central_public_origin = document
            .central_public_origin
            .as_deref()
            .and_then(canonical_central_origin)
            .ok_or(FleetTargetError::MissingFleetSettings)?;
        let client_id = document
            .owner_fleet_cli_client_id
            .filter(|client_id| !client_id.trim().is_empty())
            .ok_or(FleetTargetError::MissingFleetSettings)?;
        Ok(Self {
            #[cfg(target_os = "macos")]
            issuer_name: document.issuer,
            issuer_url,
            organization: document.organization_id,
            admin_audience,
            central_public_origin,
            client_id,
        })
    }

    pub fn matches_enrollment(&self, organization: &str, issuer: &str) -> bool {
        self.organization.as_str() == organization
            && self.issuer_url.as_str().trim_end_matches('/') == issuer.trim_end_matches('/')
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn issuer(&self) -> &str {
        &self.issuer_name
    }

    pub(crate) fn organization(&self) -> &OrganizationId {
        &self.organization
    }

    pub(crate) fn admin_audience(&self) -> &str {
        &self.admin_audience
    }

    pub(crate) fn central_ws_origin(&self) -> (Option<Host<&str>>, Option<u16>) {
        (
            self.central_public_origin.host(),
            self.central_public_origin.port_or_known_default(),
        )
    }

    /// Where this organization's Person link opens at Central. Always `wss`: the target's
    /// Central origin is https alone.
    #[must_use]
    pub fn person_link_url(&self) -> Option<Url> {
        let mut url = self.central_public_origin.clone();
        url.set_scheme("wss").ok()?;
        url.set_path(&format!(
            "/v1/organizations/{}/ws/cli",
            self.organization.as_str()
        ));
        Some(url)
    }

    pub(crate) fn client_id(&self) -> &str {
        &self.client_id
    }

    pub(crate) fn token_url(&self) -> Url {
        self.issuer_route("/api/auth/oauth2/token")
    }

    pub(crate) fn tui_gateway_ws_token_url(&self) -> Url {
        self.issuer_route(&format!(
            "/api/fleet/organizations/{}/ws/tui-gateway-token",
            self.organization.as_str()
        ))
    }

    pub(crate) fn cli_ws_token_url(&self) -> Url {
        self.issuer_route(&format!(
            "/api/fleet/organizations/{}/ws/cli-token",
            self.organization.as_str()
        ))
    }

    fn issuer_route(&self, path: &str) -> Url {
        let mut url = self.issuer_url.clone();
        url.set_path(path);
        url
    }

    pub(crate) fn device_authorization_url(&self) -> Url {
        self.issuer_route("/api/auth/device/code")
    }

    pub(crate) fn issuer_origin(&self) -> url::Origin {
        self.issuer_url.origin()
    }
}

fn canonical_central_origin(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    let canonical = url.origin().ascii_serialization();
    (url.scheme() == "https"
        && (value == canonical || value.strip_suffix('/') == Some(canonical.as_str())))
    .then_some(url)
}

#[cfg(test)]
#[path = "fleet_target_test.rs"]
mod tests;
