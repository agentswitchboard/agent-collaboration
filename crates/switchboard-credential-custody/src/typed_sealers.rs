use crate::{
    custody_backend::{CustodyAccountKey, SecretCustodyBackend, canonical_uuid},
    data_key::{CoreDataKey, CoreDataKeyCustody, DataKeyCreation},
    error::CustodyError,
    sealed_envelope::{self, encode_lp_fields},
};
use switchboard_account_contracts::AccountProfileId;
use zeroize::Zeroizing;

pub struct EnrollmentRowContext(Vec<u8>);
impl EnrollmentRowContext {
    pub fn new(
        machine_id: &str,
        organization_id: &str,
        enrollment_id: &str,
        deployment_origin: &str,
        generation: u64,
    ) -> Result<Self, CustodyError> {
        if deployment_origin.is_empty()
            || [machine_id, organization_id, enrollment_id]
                .into_iter()
                .any(|id| canonical_uuid(id).is_none())
        {
            return Err(CustodyError::InvalidContext);
        }
        let mut aad = encode_lp_fields(
            b"switchboard.enrollment-row\0",
            1,
            &[
                machine_id.as_bytes(),
                organization_id.as_bytes(),
                enrollment_id.as_bytes(),
                deployment_origin.as_bytes(),
            ],
        )?;
        aad.extend_from_slice(&generation.to_be_bytes());
        Ok(Self(aad))
    }
}

pub struct SessionSecretContext(Vec<u8>);
impl SessionSecretContext {
    pub fn new(
        machine_id: &str,
        enrollment_id: &str,
        agent_session_id: &str,
        central_session_id: &str,
    ) -> Result<Self, CustodyError> {
        if agent_session_id.is_empty()
            || [machine_id, enrollment_id, central_session_id]
                .into_iter()
                .any(|id| canonical_uuid(id).is_none())
        {
            return Err(CustodyError::InvalidContext);
        }
        encode_lp_fields(
            b"switchboard.session-secret\0",
            1,
            &[
                machine_id.as_bytes(),
                enrollment_id.as_bytes(),
                agent_session_id.as_bytes(),
                central_session_id.as_bytes(),
            ],
        )
        .map(Self)
    }
}

pub struct HarnessTokenContext {
    account: CustodyAccountKey,
    aad: Vec<u8>,
}
impl HarnessTokenContext {
    pub fn new(
        profile_id: AccountProfileId,
        harness_tag: &str,
        token_kind: &str,
        revision: u64,
    ) -> Result<Self, CustodyError> {
        if harness_tag.is_empty() || token_kind.is_empty() {
            return Err(CustodyError::InvalidContext);
        }
        let mut aad = encode_lp_fields(
            b"switchboard.harness-token\0",
            1,
            &[
                String::from(profile_id).as_bytes(),
                harness_tag.as_bytes(),
                token_kind.as_bytes(),
            ],
        )?;
        aad.extend_from_slice(&revision.to_be_bytes());
        Ok(Self {
            account: CustodyAccountKey::harness_token(profile_id),
            aad,
        })
    }
}

macro_rules! credential_text {
    ($name:ident) => {
        pub struct $name(Zeroizing<String>);
        impl $name {
            pub fn copy_from(text: &str) -> Option<Self> {
                (!text.is_empty()).then(|| Self(Zeroizing::new(text.to_owned())))
            }
            pub fn expose_secret(&self) -> &str {
                &self.0
            }
            pub fn expose_bytes(&self) -> &[u8] {
                self.0.as_bytes()
            }
        }
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("[redacted]")
            }
        }
    };
}
credential_text!(EnrollmentRowCredential);
credential_text!(SessionSecret);
credential_text!(HarnessToken);

fn open_text(
    key: &CoreDataKey,
    aad: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<String>, CustodyError> {
    let secret = sealed_envelope::open(&key.0, aad, sealed)?;
    if secret.is_empty() {
        return Err(CustodyError::InvalidSecret);
    }
    let text = std::str::from_utf8(&secret).map_err(|_| CustodyError::InvalidSecret)?;
    Ok(Zeroizing::new(text.to_owned()))
}

pub struct EnrollmentRowSealer {
    key: CoreDataKey,
}
impl EnrollmentRowSealer {
    pub fn from_key(key: CoreDataKey) -> Self {
        Self { key }
    }
    pub fn seal(
        &self,
        context: &EnrollmentRowContext,
        credential: &EnrollmentRowCredential,
    ) -> Result<Vec<u8>, CustodyError> {
        sealed_envelope::seal(&self.key.0, &context.0, credential.expose_bytes())
    }
    pub fn open(
        &self,
        context: &EnrollmentRowContext,
        sealed: &[u8],
    ) -> Result<EnrollmentRowCredential, CustodyError> {
        open_text(&self.key, &context.0, sealed).map(EnrollmentRowCredential)
    }
}

pub struct SessionSecretSealer {
    key: CoreDataKey,
}
impl SessionSecretSealer {
    pub fn load<B: SecretCustodyBackend>(
        custody: &CoreDataKeyCustody<B>,
    ) -> Result<Self, CustodyError> {
        custody
            .load(DataKeyCreation::MustExist)
            .map(|key| Self { key })
    }
    pub fn seal(
        &self,
        context: &SessionSecretContext,
        secret: &SessionSecret,
    ) -> Result<Vec<u8>, CustodyError> {
        sealed_envelope::seal(&self.key.0, &context.0, secret.expose_bytes())
    }
    pub fn open(
        &self,
        context: &SessionSecretContext,
        sealed: &[u8],
    ) -> Result<SessionSecret, CustodyError> {
        open_text(&self.key, &context.0, sealed).map(SessionSecret)
    }
}

pub struct HarnessTokenSealer {
    key: CoreDataKey,
}
impl HarnessTokenSealer {
    pub fn from_key(key: CoreDataKey) -> Self {
        Self { key }
    }

    pub fn seal(
        &self,
        context: &HarnessTokenContext,
        token: &HarnessToken,
    ) -> Result<Vec<u8>, CustodyError> {
        sealed_envelope::seal(&self.key.0, &context.aad, token.expose_bytes())
    }
    pub fn open(
        &self,
        context: &HarnessTokenContext,
        sealed: &[u8],
    ) -> Result<HarnessToken, CustodyError> {
        open_text(&self.key, &context.aad, sealed).map(HarnessToken)
    }
    pub fn store_sealed_token(
        &self,
        backend: &dyn SecretCustodyBackend,
        context: &HarnessTokenContext,
        token: &HarnessToken,
    ) -> Result<(), CustodyError> {
        backend.put_secret(&context.account, &self.seal(context, token)?)
    }
    pub fn load_sealed_token(
        &self,
        backend: &dyn SecretCustodyBackend,
        context: &HarnessTokenContext,
    ) -> Result<Option<HarnessToken>, CustodyError> {
        backend
            .read_secret(&context.account)?
            .map(|sealed| self.open(context, &sealed))
            .transpose()
    }
    pub fn delete_sealed_token(
        &self,
        backend: &dyn SecretCustodyBackend,
        profile_id: AccountProfileId,
    ) -> Result<bool, CustodyError> {
        backend.delete_secret(&CustodyAccountKey::harness_token(profile_id))
    }
}

#[cfg(test)]
#[path = "typed_sealers_test.rs"]
mod tests;

pub struct SealedTokenRestore {
    account: CustodyAccountKey,
    previous: Option<Zeroizing<Vec<u8>>>,
    pending: bool,
    backend: std::sync::Arc<dyn SecretCustodyBackend>,
}

impl SealedTokenRestore {
    pub fn capture(
        backend: std::sync::Arc<dyn SecretCustodyBackend>,
        profile: AccountProfileId,
    ) -> Result<Self, CustodyError> {
        let account = CustodyAccountKey::harness_token(profile);
        let previous = backend.read_secret(&account)?;
        Ok(Self {
            backend,
            account,
            previous,
            pending: true,
        })
    }
    pub fn commit(mut self) {
        self.pending = false;
    }
    pub fn restore(mut self) -> Result<(), CustodyError> {
        self.restore_pending()
    }
    fn restore_pending(&mut self) -> Result<(), CustodyError> {
        match &self.previous {
            Some(bytes) => self.backend.put_secret(&self.account, bytes),
            None => self.backend.delete_secret(&self.account).map(|_| ()),
        }?;
        self.pending = false;
        Ok(())
    }
}

impl Drop for SealedTokenRestore {
    fn drop(&mut self) {
        if self.pending && self.restore_pending().is_err() {
            tracing::error!("could not restore sealed profile credential");
        }
    }
}
