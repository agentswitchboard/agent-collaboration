//! Exact signed bytes are checked against keys from the configured issuer source.
use crate::{
    IssuerKeyCache, issuer_key_cache::IssuerVerificationKey,
    issuer_key_resolution::resolve_issuer_key,
};
use fleet_contracts::{IssuerKeyId, IssuerSignatureRefusal};
use fleet_runtime_ports::{Clock, IssuerKeySource, MlDsa65Verification, SignatureValidity};
use std::sync::{Arc, OnceLock};

pub struct IssuerSignatureVerifier<Platform, Source> {
    platform: Platform,
    source: Source,
    keys: Arc<IssuerKeyCache>,
    clock: Arc<dyn Clock>,
    request_key: Option<OnceLock<(IssuerKeyId, IssuerVerificationKey)>>,
}

impl<Platform: MlDsa65Verification, Source: IssuerKeySource>
    IssuerSignatureVerifier<Platform, Source>
{
    #[must_use]
    pub fn new(
        platform: Platform,
        source: Source,
        keys: Arc<IssuerKeyCache>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            source,
            keys,
            clock,
            request_key: None,
        }
    }

    /// Let one upgrade's two signature checks use the issuer key fetched for it.
    /// The verifier must be dropped when that upgrade settles.
    #[must_use]
    pub fn for_link_upgrade(mut self) -> Self {
        self.request_key = Some(OnceLock::new());
        self
    }

    pub async fn verify(
        &self,
        key_id: &str,
        signed: &[u8],
        signature: &[u8],
    ) -> Result<SignatureValidity, IssuerSignatureRefusal> {
        let Ok(signature) = <&fleet_runtime_ports::MlDsa65Signature>::try_from(signature) else {
            return Ok(SignatureValidity::Invalid);
        };
        let key_id = match IssuerKeyId::try_from(key_id.to_owned()) {
            Ok(key_id) => key_id,
            Err(_) => return Ok(SignatureValidity::Invalid),
        };
        let request_key = self.request_key.as_ref();
        let key = match request_key.and_then(OnceLock::get) {
            Some((id, key)) if *id == key_id => key.clone(),
            _ => {
                let Some(key) =
                    resolve_issuer_key(&self.source, &self.keys, self.clock.as_ref(), &key_id)
                        .await?
                else {
                    return Ok(SignatureValidity::Invalid);
                };
                key
            }
        };
        let validity = self
            .platform
            .verify_ml_dsa_65(key.public_key(), signed, signature)
            .await
            .map_err(|reason| IssuerSignatureRefusal::Crypto { reason })?;
        if matches!(validity, SignatureValidity::Valid)
            && let Some(slot) = request_key
        {
            let _ = slot.set((key_id, key));
        }
        Ok(validity)
    }
}

#[cfg(test)]
#[path = "issuer_signature_verifier_test.rs"]
mod tests;
