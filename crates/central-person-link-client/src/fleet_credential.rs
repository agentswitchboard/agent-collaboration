use std::{path::Path, sync::Arc};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    Client, StatusCode,
    header::{AUTHORIZATION, HeaderValue},
};
use router_clock::{ClockInstant, RuntimeClock, timeout_at};
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    FleetCredentialError, FleetTarget, MintErrorCode, OAuthTokenError, PersonLinkError,
    TokenExchangeError,
    dpop_proof::{DpopKey, ProofRequest},
    sign_in_body::{decode_object, read_bounded_body, read_error_code},
};

/// The Rust Central login item. Saving must atomically match the expected item or its absence.
pub trait FleetCredentialStore: Send + Sync + 'static {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError>;
    fn compare_and_save(
        &self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), FleetCredentialError>;
    /// The file whose exclusive lock serializes refreshes of this item. Every
    /// process that uses the same item must return the same path.
    fn refresh_lock_path(&self) -> &Path;
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum StoredFleetCredential {
    Ready {
        private_key: Zeroizing<String>,
        refresh_token: Zeroizing<String>,
        access: CachedFleetAccess,
    },
    /// Only a new login helps. Sign-in refused the saved one with `invalid_grant`, or an older
    /// build sent its refresh token and saved no successor.
    LoginRequired { refresh_attempt: uuid::Uuid },
}

/// A saved access token is reused only while more than this many seconds remain.
pub(crate) const ACCESS_REUSE_MARGIN_SECONDS: i64 = 60;

/// What a caller can accept from the saved access token.
#[derive(Clone)]
pub(crate) enum AccessDemand {
    /// Any saved access token outside the reuse margin.
    Usable,
    /// Sign-in refused this access token; only a different one will do.
    ReplacingRejected(Zeroizing<String>),
}

impl AccessDemand {
    pub(crate) fn accepts(&self, access: &CachedFleetAccess, clock: &dyn RuntimeClock) -> bool {
        let now_seconds = clock.now().unix_millis().div_euclid(1000);
        let outside_margin =
            now_seconds.saturating_add(ACCESS_REUSE_MARGIN_SECONDS) < access.expires_at_seconds;
        outside_margin
            && match self {
                Self::Usable => true,
                Self::ReplacingRejected(rejected) => access.token != *rejected,
            }
    }

    /// Whether a refresh made for `active` also serves this demand. A refresh for `Usable`
    /// may return the very token this caller had refused.
    pub(crate) fn is_answered_by_refresh_for(&self, active: &Self) -> bool {
        match (self, active) {
            (Self::Usable, Self::Usable | Self::ReplacingRejected(_)) => true,
            (Self::ReplacingRejected(_), Self::Usable) => false,
            (Self::ReplacingRejected(rejected), Self::ReplacingRejected(replacing)) => {
                rejected == replacing
            }
        }
    }
}

/// The last access token Sign-in issued for the saved key, reused until near its expiry.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CachedFleetAccess {
    pub(crate) token: Zeroizing<String>,
    /// The `exp` claim `verify_binding` read from the token.
    pub(crate) expires_at_seconds: i64,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
    token_type: TokenType,
}

pub(crate) struct FleetTokenExchange {
    pub(crate) access: CachedFleetAccess,
    pub(crate) refresh_token: Zeroizing<String>,
}

#[derive(Deserialize)]
enum TokenType {
    DPoP,
}

#[derive(Deserialize)]
struct TokenBinding {
    organization_id: fleet_identity_protocol::OrganizationId,
    aud: String,
    client_id: String,
    token_profile: FleetTokenProfile,
    cnf: KeyConfirmation,
    exp: fleet_identity_protocol::UnixSeconds,
}

#[derive(Deserialize)]
enum FleetTokenProfile {
    #[serde(rename = "person-fleet")]
    PersonFleet,
}

#[derive(Deserialize)]
struct KeyConfirmation {
    jkt: String,
}

pub(crate) struct FleetAccessGrant {
    access_token: Zeroizing<String>,
    key: DpopKey,
    expires_at_seconds: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliWsTokenResponse {
    token: Zeroizing<String>,
    url: String,
}

#[derive(Clone, Copy)]
pub(crate) enum CliMintAttempt {
    Initial,
    CentralUnavailable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliWsTokenRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    target_machine_id: Option<&'a workspace_ids::MachineId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_attempt: Option<&'static str>,
}

pub(crate) struct CliWsUpgrade {
    pub(crate) token: Zeroizing<String>,
    pub(crate) url: Url,
}

impl FleetAccessGrant {
    pub(crate) fn new(access: CachedFleetAccess, key: DpopKey) -> Self {
        Self {
            access_token: access.token,
            key,
            expires_at_seconds: access.expires_at_seconds,
        }
    }

    pub(crate) fn access_token(&self) -> &str {
        &self.access_token
    }

    pub(crate) fn has_expired(&self, clock: &dyn RuntimeClock) -> bool {
        clock.now().unix_millis().div_euclid(1000) >= self.expires_at_seconds
    }

    pub(crate) async fn mint_cli_upgrade(
        &self,
        http: &Client,
        target: &FleetTarget,
        clock: &dyn RuntimeClock,
        deadline: ClockInstant,
        attempt: CliMintAttempt,
    ) -> Result<CliWsUpgrade, PersonLinkError> {
        self.mint_upgrade(http, target, clock, deadline, attempt, None)
            .await
    }

    /// Asks Sign-in for one single-use WebSocket credential and logs a failure.
    pub(crate) async fn mint_upgrade(
        &self,
        http: &Client,
        target: &FleetTarget,
        clock: &dyn RuntimeClock,
        deadline: ClockInstant,
        attempt: CliMintAttempt,
        target_machine_id: Option<&workspace_ids::MachineId>,
    ) -> Result<CliWsUpgrade, PersonLinkError> {
        let minting = self.request_upgrade(http, target, clock, attempt, target_machine_id);
        let minted = timeout_at(clock, deadline, minting)
            .await
            .unwrap_or(Err(PersonLinkError::Deadline));
        if let Err(error) = &minted {
            tracing::warn!(
                step = "mint_upgrade",
                failure_kind = error.failure_kind(),
                http_status = error.http_status(),
                "Sign-in issued no WebSocket credential for the saved Central login"
            );
        }
        minted
    }

    async fn request_upgrade(
        &self,
        http: &Client,
        target: &FleetTarget,
        clock: &dyn RuntimeClock,
        attempt: CliMintAttempt,
        target_machine_id: Option<&workspace_ids::MachineId>,
    ) -> Result<CliWsUpgrade, PersonLinkError> {
        let url = match target_machine_id {
            Some(_) => target.tui_gateway_ws_token_url(),
            None => target.cli_ws_token_url(),
        };
        let proof = self.key.proof(
            ProofRequest::CliWsToken {
                access_token: &self.access_token,
            },
            &url,
            clock,
        )?;
        let authorization = Zeroizing::new(format!("DPoP {}", self.access_token.as_str()));
        let mut authorization = HeaderValue::from_str(&authorization)
            .map_err(|_| FleetCredentialError::Exchange(TokenExchangeError::InvalidResponse))?;
        authorization.set_sensitive(true);
        let body = CliWsTokenRequest {
            target_machine_id,
            previous_attempt: match attempt {
                CliMintAttempt::Initial => None,
                CliMintAttempt::CentralUnavailable => Some("not-opened"),
            },
        };
        let mut response = http
            .post(url)
            .header(AUTHORIZATION, authorization)
            .header("dpop", proof)
            .json(&body)
            .send()
            .await
            .map_err(|_| PersonLinkError::MintTransport)?;
        let status = response.status();
        if status != StatusCode::OK {
            let error = if status == StatusCode::UNAUTHORIZED {
                read_error_code(&mut response)
                    .await
                    .map(|code| MintErrorCode::from_code(&code))
            } else {
                None
            };
            return Err(PersonLinkError::MintRefused { status, error });
        }
        const INVALID: PersonLinkError = PersonLinkError::InvalidMintResponse;
        let body = read_bounded_body(&mut response)
            .await
            .map_err(|_| INVALID)?;
        CliWsUpgrade::decode(&body, target)
    }
}

impl CliWsUpgrade {
    fn decode(body: &[u8], target: &FleetTarget) -> Result<Self, PersonLinkError> {
        const INVALID: PersonLinkError = PersonLinkError::InvalidMintResponse;
        let CliWsTokenResponse { token, url } =
            serde_json::from_slice(body).map_err(|_| INVALID)?;
        let expected = target.person_link_url().ok_or(INVALID)?;
        let expected_path = expected.path();
        let (authority, path) = url
            .strip_prefix("wss://")
            .and_then(|url| url.split_once('/'))
            .ok_or(INVALID)?;
        if authority.is_empty()
            || authority.contains(['@', '\\', '?', '#'])
            || authority
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
            || expected_path.strip_prefix('/') != Some(path)
            || token.is_empty()
            || token.len() > 16 * 1024
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(INVALID);
        }
        let url = Url::parse(&url).map_err(|_| INVALID)?;
        if url.scheme() != "wss"
            || url.path() != expected_path
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || (url.host(), url.port_or_known_default()) != target.central_ws_origin()
        {
            return Err(INVALID);
        }
        Ok(CliWsUpgrade { token, url })
    }
}

#[cfg(test)]
#[path = "fleet_credential_test.rs"]
mod tests;

pub(crate) async fn load_item(
    store: Arc<dyn FleetCredentialStore>,
) -> Result<Option<Zeroizing<Vec<u8>>>, FleetCredentialError> {
    tokio::task::spawn_blocking(move || store.load())
        .await
        .map_err(|_| FleetCredentialError::Read)?
}

pub(crate) async fn save_item(
    store: Arc<dyn FleetCredentialStore>,
    expected: Option<Zeroizing<Vec<u8>>>,
    replacement: Zeroizing<Vec<u8>>,
) -> Result<(), FleetCredentialError> {
    tokio::task::spawn_blocking(move || {
        store.compare_and_save(
            expected.as_ref().map(|bytes| bytes.as_slice()),
            &replacement,
        )
    })
    .await
    .map_err(|_| FleetCredentialError::Save)?
}

pub(crate) fn encode_login(
    private_key: Zeroizing<String>,
    tokens: FleetTokenExchange,
) -> Result<Zeroizing<Vec<u8>>, FleetCredentialError> {
    encode_item(&StoredFleetCredential::Ready {
        private_key,
        refresh_token: tokens.refresh_token,
        access: tokens.access,
    })
}

/// Any item this build cannot read, including one an older build wrote, asks for a new login.
pub(crate) fn decode_item(item: &[u8]) -> Result<StoredFleetCredential, FleetCredentialError> {
    let credential: StoredFleetCredential =
        serde_json::from_slice(item).map_err(|_| FleetCredentialError::InvalidStoredCredential)?;
    if let StoredFleetCredential::Ready { refresh_token, .. } = &credential
        && refresh_token.is_empty()
    {
        return Err(FleetCredentialError::InvalidStoredCredential);
    }
    Ok(credential)
}

pub(crate) fn encode_item(
    credential: &StoredFleetCredential,
) -> Result<Zeroizing<Vec<u8>>, FleetCredentialError> {
    serde_json::to_vec(credential)
        .map(Zeroizing::new)
        .map_err(|_| FleetCredentialError::Save)
}

pub(crate) async fn exchange_token(
    http: &Client,
    target: &FleetTarget,
    refresh_token: &str,
    proof: HeaderValue,
    thumbprint: &str,
) -> Result<FleetTokenExchange, TokenExchangeError> {
    let form = [
        ("client_id", target.client_id()),
        ("resource", target.admin_audience()),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    let mut response = http
        .post(target.token_url())
        .header("dpop", proof)
        .form(&form)
        .send()
        .await
        .map_err(|error| {
            // A connector failure (name resolution, TCP connect, TLS handshake)
            // happens before the request is written, so Sign-in never saw it.
            if error.is_connect() {
                TokenExchangeError::Unreached
            } else {
                TokenExchangeError::Transport
            }
        })?;
    let status = response.status();
    if status != StatusCode::OK {
        let oauth_error = if status == StatusCode::BAD_REQUEST {
            read_error_code(&mut response)
                .await
                .map(|code| OAuthTokenError::from_code(&code))
        } else {
            None
        };
        return Err(TokenExchangeError::Refused {
            status,
            oauth_error,
        });
    }
    let body = read_bounded_body(&mut response)
        .await
        .map_err(|_| TokenExchangeError::InvalidResponse)?;
    decode_and_verify_token_response(&body, target, thumbprint)
}

pub(crate) fn decode_and_verify_token_response(
    body: &[u8],
    target: &FleetTarget,
    thumbprint: &str,
) -> Result<FleetTokenExchange, TokenExchangeError> {
    let invalid = TokenExchangeError::InvalidResponse;
    let tokens: TokenResponse = decode_object(body).map_err(|_| invalid)?;
    let TokenType::DPoP = tokens.token_type;
    if tokens.access_token.is_empty() || tokens.refresh_token.is_empty() {
        return Err(invalid);
    }
    let expires_at_seconds = verify_binding(&tokens.access_token, target, thumbprint)?;
    Ok(FleetTokenExchange {
        access: CachedFleetAccess {
            token: tokens.access_token,
            expires_at_seconds,
        },
        refresh_token: tokens.refresh_token,
    })
}

fn verify_binding(
    access_token: &str,
    target: &FleetTarget,
    thumbprint: &str,
) -> Result<i64, TokenExchangeError> {
    let mismatch = TokenExchangeError::Binding;
    let mut parts = access_token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(mismatch);
    };
    if header.is_empty() || signature.is_empty() {
        return Err(mismatch);
    }
    let payload = Zeroizing::new(URL_SAFE_NO_PAD.decode(payload).map_err(|_| mismatch)?);
    let binding: TokenBinding = serde_json::from_slice(&payload).map_err(|_| mismatch)?;
    if binding.aud != target.admin_audience()
        || binding.client_id != target.client_id()
        || binding.organization_id != *target.organization()
        || binding.cnf.jkt != thumbprint
        || !matches!(binding.token_profile, FleetTokenProfile::PersonFleet)
    {
        return Err(mismatch);
    }
    // The issuer's HTTPS response supplies this access token. Sign-in verifies its signature.
    Ok(binding.exp.0)
}
