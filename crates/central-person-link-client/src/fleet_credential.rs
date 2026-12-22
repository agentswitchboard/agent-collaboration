use std::{path::Path, sync::Arc};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::{
    Client, Response, StatusCode,
    header::{AUTHORIZATION, HeaderValue},
};
use router_clock::RuntimeClock;
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    FleetCredentialError, FleetTarget, PersonLinkError, TokenExchangeError,
    dpop_proof::{DpopKey, ProofRequest},
};

/// The label belongs to the same read as the bytes. Its format may differ from
/// the label this build would generate for those bytes.
#[derive(Clone)]
pub struct LoadedCredential {
    pub bytes: Zeroizing<Vec<u8>>,
    pub observed_label: Option<String>,
}

pub enum ExpectedCredential<'a> {
    Absent,
    /// Refresh, marker and rollback writes require a matching Keychain label.
    /// A missing label returns `FleetCredentialError::Changed`.
    Observed(&'a LoadedCredential),
    /// Explicit `central login` matches the observed label when present.
    /// Only this operation can replace an unlabeled item by service and account.
    ReplaceExisting(&'a LoadedCredential),
}

/// The Rust Central login item. Saving must atomically match the expected item or its absence.
pub trait FleetCredentialStore: Send + Sync + 'static {
    fn load(&self) -> Result<Option<LoadedCredential>, FleetCredentialError>;
    fn compare_and_save(
        &self,
        expected: ExpectedCredential<'_>,
        replacement: &[u8],
    ) -> Result<LoadedCredential, FleetCredentialError>;
    /// The file whose exclusive lock serializes refreshes of this item. Every
    /// process that uses the same item must return the same path.
    fn refresh_lock_path(&self) -> &Path;
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum StoredFleetCredential {
    Ready {
        ml_dsa_65_seed: Zeroizing<String>,
        refresh_token: Zeroizing<String>,
        access: CachedFleetAccess,
    },
    /// A refresh sent, or may have sent, the predecessor and saved no successor.
    LoginRequired { refresh_attempt: uuid::Uuid },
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
        attempt: CliMintAttempt,
    ) -> Result<CliWsUpgrade, PersonLinkError> {
        self.mint_upgrade(http, target, clock, attempt, None).await
    }

    pub(crate) async fn mint_upgrade(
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
        if response.status() != StatusCode::OK {
            return Err(PersonLinkError::MintRefused(response.status()));
        }
        let invalid = PersonLinkError::InvalidMintResponse;
        let body = read_token_body(&mut response).await.ok_or(invalid)?;
        CliWsUpgrade::decode(&body, target)
    }
}

impl CliWsUpgrade {
    fn decode(body: &[u8], target: &FleetTarget) -> Result<Self, PersonLinkError> {
        let invalid = PersonLinkError::InvalidMintResponse;
        let CliWsTokenResponse { token, url } =
            serde_json::from_slice(body).map_err(|_| invalid)?;
        let expected_path = format!(
            "/v1/organizations/{}/ws/cli",
            target.organization().as_str()
        );
        let (authority, path) = url
            .strip_prefix("wss://")
            .and_then(|url| url.split_once('/'))
            .ok_or(invalid)?;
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
            return Err(invalid);
        }
        let url = Url::parse(&url).map_err(|_| invalid)?;
        if url.scheme() != "wss"
            || url.path() != expected_path
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || (url.host(), url.port_or_known_default()) != target.central_ws_origin()
        {
            return Err(invalid);
        }
        Ok(CliWsUpgrade { token, url })
    }
}

#[cfg(test)]
#[path = "fleet_credential_test.rs"]
mod tests;

pub(crate) enum TokenGrant<'grant> {
    Refresh(&'grant str),
    AuthorizationCode {
        code: &'grant str,
        verifier: &'grant str,
        redirect: &'grant str,
    },
}

pub(crate) enum OwnedExpectedCredential {
    Absent,
    Observed(LoadedCredential),
    ReplaceExisting(LoadedCredential),
}

impl OwnedExpectedCredential {
    fn as_borrowed(&self) -> ExpectedCredential<'_> {
        match self {
            Self::Absent => ExpectedCredential::Absent,
            Self::Observed(loaded) => ExpectedCredential::Observed(loaded),
            Self::ReplaceExisting(loaded) => ExpectedCredential::ReplaceExisting(loaded),
        }
    }
}

pub(crate) async fn load_item(
    store: Arc<dyn FleetCredentialStore>,
) -> Result<Option<LoadedCredential>, FleetCredentialError> {
    tokio::task::spawn_blocking(move || store.load())
        .await
        .map_err(|_| FleetCredentialError::Read)?
}

pub(crate) async fn save_item(
    store: Arc<dyn FleetCredentialStore>,
    expected: OwnedExpectedCredential,
    replacement: Zeroizing<Vec<u8>>,
) -> Result<LoadedCredential, FleetCredentialError> {
    tokio::task::spawn_blocking(move || {
        store.compare_and_save(expected.as_borrowed(), &replacement)
    })
    .await
    .map_err(|_| FleetCredentialError::Save)?
}

pub(crate) async fn save_login(
    store: Arc<dyn FleetCredentialStore>,
    expected: OwnedExpectedCredential,
    ml_dsa_65_seed: Zeroizing<String>,
    tokens: FleetTokenExchange,
) -> Result<LoadedCredential, FleetCredentialError> {
    let credential = StoredFleetCredential::Ready {
        ml_dsa_65_seed,
        refresh_token: tokens.refresh_token,
        access: tokens.access,
    };
    save_item(store, expected, encode_item(&credential)?).await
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
    grant: TokenGrant<'_>,
    proof: HeaderValue,
    thumbprint: &str,
) -> Result<FleetTokenExchange, TokenExchangeError> {
    let mut form = vec![
        ("client_id", target.client_id()),
        ("resource", target.admin_audience()),
    ];
    match grant {
        TokenGrant::Refresh(refresh_token) => form.extend([
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ]),
        TokenGrant::AuthorizationCode {
            code,
            verifier,
            redirect,
        } => form.extend([
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
        ]),
    }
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
    if !response.status().is_success() {
        return Err(TokenExchangeError::Refused(response.status()));
    }
    let invalid = TokenExchangeError::InvalidResponse;
    let body = read_token_body(&mut response).await.ok_or(invalid)?;
    let tokens: TokenResponse = serde_json::from_slice(&body).map_err(|_| invalid)?;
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

async fn read_token_body(response: &mut Response) -> Option<Zeroizing<Vec<u8>>> {
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > 64 * 1024 {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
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
        || binding.cnf.jkt != thumbprint
        || !matches!(binding.token_profile, FleetTokenProfile::PersonFleet)
    {
        return Err(mismatch);
    }
    // The issuer's HTTPS response supplies this access token. Sign-in verifies its signature.
    Ok(binding.exp.0)
}
