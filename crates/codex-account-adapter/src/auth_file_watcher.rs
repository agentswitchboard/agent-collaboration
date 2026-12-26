use crate::{
    CodexAdapterError as Error, CodexRpcTransport, profile_directory::check_auth_path,
    transport::request_typed, wire::encode_account_read_params,
};
use rustix::fs::{Mode, OFlags, open};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use std::{
    fmt,
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};
use vendor_protocol::codex::Account;
use zeroize::Zeroizing;

const MAX_AUTH_BYTES: usize = 1024 * 1024;

pub struct AuthFileFingerprint {
    account_id: String,
    file_revision: Zeroizing<[u8; 64]>,
    access_digest: Zeroizing<[u8; 64]>,
}
impl fmt::Debug for AuthFileFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AuthFileFingerprint([redacted])")
    }
}
impl AuthFileFingerprint {
    pub fn same_revision(&self, other: &Self) -> bool {
        self.file_revision == other.file_revision
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum AuthAdoptionOutcome {
    RefusedFirstLogin,
    PrincipalMismatch,
    Adopted,
}

#[derive(Deserialize)]
struct Document<'a> {
    auth_mode: &'a str,
    #[serde(borrow)]
    tokens: Tokens<'a>,
}
#[derive(Deserialize)]
struct Tokens<'a> {
    account_id: &'a str,
    access_token: &'a str,
}

fn failed(reason: &'static str) -> Error {
    Error::AdoptionFailed { reason }
}

fn read_private_auth(path: &Path) -> Result<(Zeroizing<Vec<u8>>, Metadata), Error> {
    check_auth_path(path)?;
    let file = File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| failed("cannot open auth file"))?,
    );
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o7777 != 0o600
        || meta.len() > 1_048_576
    {
        return Err(failed("invalid auth file"));
    }
    // Allocate the full bound up front so growth cannot discard an unwiped allocation.
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_AUTH_BYTES + 1));
    file.take(1_048_577).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_AUTH_BYTES {
        return Err(failed("oversized auth file"));
    }
    Ok((bytes, meta))
}

pub fn read_auth_file_fingerprint(path: &Path) -> Result<AuthFileFingerprint, Error> {
    let (bytes, _metadata) = read_private_auth(path)?;
    fingerprint_document(&bytes)
}

#[derive(Deserialize)]
struct ApiKeyDocument<'a> {
    #[serde(borrow)]
    auth_mode: Option<&'a str>,
    #[serde(rename = "OPENAI_API_KEY")]
    api_key: &'a str,
    tokens: Option<serde::de::IgnoredAny>,
}

fn check_api_key_document(bytes: &[u8], expected: Option<&str>) -> Result<(), Error> {
    let document: ApiKeyDocument<'_> =
        serde_json::from_slice(bytes).map_err(|_| failed("invalid API key file"))?;
    if document.tokens.is_some()
        || document
            .auth_mode
            .is_some_and(|mode| !matches!(mode, "apikey" | "apiKey" | "api_key" | "api-key"))
        || crate::wire::validate_api_key(document.api_key).is_err()
        || expected.is_some_and(|key| key != document.api_key)
    {
        return Err(failed("unexpected API key file"));
    }
    Ok(())
}

pub(crate) async fn verify_api_key_file(
    path: std::path::PathBuf,
    expected: Option<Zeroizing<String>>,
) -> Result<Metadata, Error> {
    tokio::task::spawn_blocking(move || {
        let (bytes, metadata) = read_private_auth(&path)?;
        check_api_key_document(&bytes, expected.as_ref().map(|key| key.as_str()))?;
        Ok(metadata)
    })
    .await
    .map_err(|_| failed("auth read interrupted"))?
}

fn fingerprint_document(bytes: &[u8]) -> Result<AuthFileFingerprint, Error> {
    let document: Document<'_> =
        serde_json::from_slice(bytes).map_err(|_| failed("invalid auth file"))?;
    let tokens = document.tokens;
    if document.auth_mode != "chatgpt"
        || tokens.account_id.trim().is_empty()
        || tokens.access_token.trim().is_empty()
    {
        return Err(failed("missing managed identity"));
    }
    let token = Zeroizing::new(tokens.access_token.to_owned());
    Ok(AuthFileFingerprint {
        account_id: tokens.account_id.to_owned(),
        file_revision: Zeroizing::new(Sha512::digest(bytes).into()),
        access_digest: Zeroizing::new(Sha512::digest(token.as_bytes()).into()),
    })
}

async fn fingerprint(path: &Path) -> Result<AuthFileFingerprint, Error> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || read_auth_file_fingerprint(&path))
        .await
        .map_err(|_| failed("auth read interrupted"))?
}

pub async fn verify_auth_reload_adoption(
    auth_path: &Path,
    transport: &mut impl CodexRpcTransport,
    expected_account_id: Option<&str>,
) -> Result<AuthAdoptionOutcome, Error> {
    let before = fingerprint(auth_path).await?;
    if expected_account_id.is_some_and(|id| id != before.account_id) {
        return Ok(AuthAdoptionOutcome::PrincipalMismatch);
    }
    let response = request_typed(transport, encode_account_read_params(true)).await?;
    match response.account.flatten() {
        None => return Ok(AuthAdoptionOutcome::RefusedFirstLogin),
        Some(Account::Chatgpt(_)) => {}
        Some(Account::ApiKey(_) | Account::AmazonBedrock(_) | Account::Gcp(_)) => {
            return Ok(AuthAdoptionOutcome::PrincipalMismatch);
        }
    }
    if !response
        .workspace_routing
        .flatten()
        .is_some_and(|route| route.chatgpt_account_id == before.account_id)
    {
        return Ok(AuthAdoptionOutcome::PrincipalMismatch);
    }
    let digest = {
        let mut status = transport
            .request(
                "getAuthStatus",
                json!({"includeToken":true,"refreshToken":false}),
            )
            .await?;
        let Some(Value::String(token)) = status.get_mut("authToken").map(Value::take) else {
            return Err(failed("no cached token"));
        };
        let token = Zeroizing::new(token);
        if token.trim().is_empty() {
            return Err(failed("empty cached token"));
        }
        Zeroizing::<[u8; 64]>::new(Sha512::digest(token.as_bytes()).into())
    };
    let after = fingerprint(auth_path).await?;
    if after.account_id != before.account_id {
        return Ok(AuthAdoptionOutcome::PrincipalMismatch);
    }
    if digest != after.access_digest {
        return Err(failed("cached token differs from active file"));
    }
    Ok(AuthAdoptionOutcome::Adopted)
}

#[cfg(test)]
#[path = "auth_file_watcher_test.rs"]
mod tests;
