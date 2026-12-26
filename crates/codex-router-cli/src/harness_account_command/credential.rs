use super::{Accounts, Error, Output};
use codex_router_core::redaction::SecretString;
use codex_router_host::HarnessDefaultHomes;
use switchboard_account_contracts::{AccountHarnessKind, AccountProfileId, HarnessAuthMethod};
use tokio::io::AsyncReadExt;

pub(super) async fn read_credential() -> Result<SecretString, Error> {
    let mut input = String::new();
    // Allow one CRLF and one extra byte to detect an oversized input.
    let limit = u64::try_from(HarnessDefaultHomes::MAX_CREDENTIAL_BYTES)
        .map_err(|_| Error::InvalidCredential)?;
    tokio::io::stdin()
        .take(limit + 3)
        .read_to_string(&mut input)
        .await
        .map_err(|_| Error::InvalidCredential)?;
    parse_credential(input)
}

pub(super) fn parse_credential(mut input: String) -> Result<SecretString, Error> {
    if input.ends_with('\n') {
        input.pop();
        if input.ends_with('\r') {
            input.pop();
        }
    }
    if input.len() > HarnessDefaultHomes::MAX_CREDENTIAL_BYTES
        || input.trim().is_empty()
        || input.chars().any(char::is_control)
    {
        return Err(Error::InvalidCredential);
    }
    Ok(SecretString::new(input))
}

impl Accounts {
    pub(super) async fn seal(
        &self,
        harness: AccountHarnessKind,
        id: AccountProfileId,
    ) -> Result<Output, Error> {
        let profile = self.harness_profile(harness, id).await?;
        if profile.auth_method == HarnessAuthMethod::OAuth {
            return Err(Error::OAuthCannotSeal);
        }
        let credential = read_credential().await?;
        HarnessDefaultHomes::beside_codex_home(&self.default_home)?
            .seal_profile_credential(
                std::path::absolute(&self.root)?,
                &profile,
                credential.expose_secret(),
                self.clock.clone(),
            )
            .await?;
        Ok(Output::Sealed(profile))
    }
}
