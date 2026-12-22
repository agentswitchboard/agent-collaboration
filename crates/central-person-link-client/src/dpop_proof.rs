use aws_lc_rs::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::header::HeaderValue;
use router_clock::RuntimeClock;
use serde::Serialize;
use url::Url;
use zeroize::Zeroizing;

use crate::{FleetCredentialError, clock_uuid};

const ML_DSA_65_SEED_BYTES: usize = 32;
const ML_DSA_65_PUBLIC_KEY_BYTES: usize = 1_952;
const ML_DSA_65_SIGNATURE_BYTES: usize = 3_309;
const MAX_DPOP_PROOF_BYTES: usize = 12_288;

#[derive(Serialize)]
struct PublicJwk {
    // Lexicographic member order is part of RFC 7638 / draft-ietf-cose-dilithium thumbprinting.
    alg: &'static str,
    kty: &'static str,
    #[serde(rename = "pub")]
    pub_key: String,
}

pub(crate) struct DpopKey {
    public: PublicJwk,
    signing: PqdsaKeyPair,
}

pub(crate) enum ProofRequest<'request> {
    TokenEndpoint,
    CliWsToken { access_token: &'request str },
}

impl DpopKey {
    pub(crate) fn generate() -> Result<(Self, Zeroizing<String>), FleetCredentialError> {
        let mut seed = Zeroizing::new([0u8; ML_DSA_65_SEED_BYTES]);
        SystemRandom::new()
            .fill(seed.as_mut())
            .map_err(|_| FleetCredentialError::Proof)?;
        let encoded = Zeroizing::new(URL_SAFE_NO_PAD.encode(seed.as_slice()));
        Ok((Self::import(&encoded)?, encoded))
    }

    pub(crate) fn import(encoded: &str) -> Result<Self, FleetCredentialError> {
        let invalid = FleetCredentialError::InvalidStoredCredential;
        let decoded = Zeroizing::new(URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid)?);
        if decoded.len() != ML_DSA_65_SEED_BYTES
            || Zeroizing::new(URL_SAFE_NO_PAD.encode(decoded.as_slice())).as_str() != encoded
        {
            return Err(invalid);
        }
        let mut seed = Zeroizing::new([0u8; ML_DSA_65_SEED_BYTES]);
        seed.copy_from_slice(&decoded);
        let signing =
            PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_slice()).map_err(|_| invalid)?;
        let public = signing.public_key().as_ref();
        if public.len() != ML_DSA_65_PUBLIC_KEY_BYTES {
            return Err(invalid);
        }
        Ok(Self {
            public: PublicJwk {
                alg: "ML-DSA-65",
                kty: "AKP",
                pub_key: URL_SAFE_NO_PAD.encode(public),
            },
            signing,
        })
    }

    pub(crate) fn thumbprint(&self) -> Result<String, FleetCredentialError> {
        let canonical =
            serde_json::to_vec(&self.public).map_err(|_| FleetCredentialError::Proof)?;
        Ok(sha256_base64url(&canonical))
    }

    pub(crate) fn proof(
        &self,
        request: ProofRequest<'_>,
        url: &Url,
        clock: &dyn RuntimeClock,
    ) -> Result<HeaderValue, FleetCredentialError> {
        #[derive(Serialize)]
        struct DpopHeader<'key> {
            typ: &'static str,
            alg: &'static str,
            jwk: &'key PublicJwk,
        }

        #[derive(Serialize)]
        struct DpopClaims<'request> {
            jti: uuid::Uuid,
            htm: &'static str,
            htu: &'request str,
            iat: i64,
            #[serde(skip_serializing_if = "Option::is_none")]
            ath: Option<String>,
        }

        let now_ms = clock.now().unix_millis();
        let token_hash = match request {
            ProofRequest::TokenEndpoint => None,
            ProofRequest::CliWsToken { access_token } => {
                Some(sha256_base64url(access_token.as_bytes()))
            }
        };
        let header = encode_segment(&DpopHeader {
            typ: "dpop+jwt",
            alg: self.public.alg,
            jwk: &self.public,
        })?;
        let claims = encode_segment(&DpopClaims {
            jti: clock_uuid(now_ms),
            htm: "POST",
            htu: url.as_str(),
            iat: now_ms.div_euclid(1_000),
            ath: token_hash,
        })?;
        let input = format!("{header}.{claims}");
        let mut signature = [0u8; ML_DSA_65_SIGNATURE_BYTES];
        let written = self
            .signing
            .sign(input.as_bytes(), &mut signature)
            .map_err(|_| FleetCredentialError::Proof)?;
        if written != ML_DSA_65_SIGNATURE_BYTES {
            return Err(FleetCredentialError::Proof);
        }
        let proof_text = format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.as_slice()));
        if proof_text.len() > MAX_DPOP_PROOF_BYTES {
            return Err(FleetCredentialError::Proof);
        }
        let mut proof =
            HeaderValue::from_str(&proof_text).map_err(|_| FleetCredentialError::Proof)?;
        proof.set_sensitive(true);
        Ok(proof)
    }
}

pub(crate) fn oauth_nonce() -> Result<Zeroizing<String>, FleetCredentialError> {
    let mut bytes = Zeroizing::new([0; 32]);
    SystemRandom::new()
        .fill(bytes.as_mut())
        .map_err(|_| FleetCredentialError::Proof)?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice())))
}

pub(crate) fn sha256_base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, bytes))
}

fn encode_segment(value: &impl Serialize) -> Result<String, FleetCredentialError> {
    let bytes = serde_json::to_vec(value).map_err(|_| FleetCredentialError::Proof)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(test)]
#[path = "dpop_proof_test.rs"]
mod tests;
