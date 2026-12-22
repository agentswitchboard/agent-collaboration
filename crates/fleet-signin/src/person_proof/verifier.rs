//! Verify issuer signatures on person-link bearers.
use super::{
    compact_jwt::{CompactJwt, MAX_SAFE_INTEGER, from_json},
    refusal::PersonRequestRefusal,
    signed_claims::PersonTokenHeader,
};
use crate::IssuerSignatureVerifier;
use fleet_runtime_ports::{Clock, IssuerKeySource, MlDsa65Verification, SignatureValidity};
use std::sync::Arc;

/// The deployment's trust: who signs person tokens, the audience they name for
/// central's admin surface, and central's configured external origin.
#[derive(Clone, Debug)]
pub struct PersonRequestPolicy {
    pub issuer: String,
    pub audience: String,
    /// `https://host[:port]` only.
    pub public_origin: String,
}

pub struct PersonProofVerifier<Ml, Keys> {
    signatures: IssuerSignatureVerifier<Ml, Keys>,
    clock: Arc<dyn Clock>,
    policy: PersonRequestPolicy,
}

impl<Ml: MlDsa65Verification, Keys: IssuerKeySource> PersonProofVerifier<Ml, Keys> {
    #[must_use]
    pub fn new(
        signatures: IssuerSignatureVerifier<Ml, Keys>,
        clock: Arc<dyn Clock>,
        policy: PersonRequestPolicy,
    ) -> Self {
        Self {
            signatures,
            clock,
            policy,
        }
    }

    /// The protected header's key id, once its algorithm and type are acceptable.
    pub(super) fn signed_token_key(
        &self,
        parsed_token: &CompactJwt,
    ) -> Result<String, PersonRequestRefusal> {
        let header: PersonTokenHeader = from_json(
            &parsed_token.header,
            PersonRequestRefusal::UnsupportedHeader,
        )?;
        if header.alg != "ML-DSA-65"
            || !fleet_runtime_ports::canonical_uuid_v7(&header.kid)
            || header.typ.as_deref() != Some("at+jwt")
        {
            return Err(PersonRequestRefusal::UnsupportedHeader);
        }
        Ok(header.kid)
    }

    /// Checks the signature against the issuer's published key; this may fetch keys.
    pub(super) async fn check_token_signature(
        &self,
        key_id: &str,
        parsed_token: &CompactJwt,
    ) -> Result<(), PersonRequestRefusal> {
        match self
            .signatures
            .verify(key_id, &parsed_token.signed, &parsed_token.signature)
            .await
        {
            Ok(SignatureValidity::Valid) => {}
            Ok(SignatureValidity::Invalid) => return Err(PersonRequestRefusal::TokenSignature),
            Err(fleet_contracts::IssuerSignatureRefusal::Keys(
                fleet_contracts::IssuerKeysUnavailable::MalformedKeySet
                | fleet_contracts::IssuerKeysUnavailable::CacheUnavailable,
            )) => {
                return Err(PersonRequestRefusal::IssuerKey);
            }
            Err(
                fleet_contracts::IssuerSignatureRefusal::Keys(
                    fleet_contracts::IssuerKeysUnavailable::Fetch { .. }
                    | fleet_contracts::IssuerKeysUnavailable::RegressiveKeySetOrder
                    | fleet_contracts::IssuerKeysUnavailable::ConflictingKeySetAtSameOrder
                    | fleet_contracts::IssuerKeysUnavailable::RefreshThrottled
                    | fleet_contracts::IssuerKeysUnavailable::InvalidClock,
                )
                | fleet_contracts::IssuerSignatureRefusal::Crypto { .. },
            ) => return Err(PersonRequestRefusal::VerificationUnavailable),
        }
        Ok(())
    }

    pub(super) fn clock_millis(&self) -> i64 {
        self.clock.now().unix_millis()
    }

    pub(super) fn trusted_issuer(&self) -> &str {
        &self.policy.issuer
    }
}

/// `N − 65000 < T ≤ N + 5000` (T04 with the 5-second leeway on both sides).
pub fn in_request_window(timestamp_ms: i64, now_ms: i64) -> bool {
    timestamp_ms > now_ms - 65_000 && timestamp_ms <= now_ms + 5_000
}

pub(super) struct PersonLifetime {
    pub(super) expires_seconds: i64,
    pub(super) snapshot_ms: i64,
    pub(super) snapshot_expires_ms: i64,
    pub(super) session_expires_ms: i64,
}

pub(super) fn validate_person_lifetime(
    lifetime: PersonLifetime,
    now_ms: i64,
    snapshot_skew_ms: i64,
) -> Result<i64, PersonRequestRefusal> {
    let jwt_expiry_ms = lifetime
        .expires_seconds
        .checked_mul(1000)
        .filter(|value| *value <= MAX_SAFE_INTEGER)
        .ok_or(PersonRequestRefusal::ExpiryBounds)?;
    let snapshot = lifetime.snapshot_ms;
    let snapshot_deadline = lifetime.snapshot_expires_ms;
    let session_deadline = lifetime.session_expires_ms;
    if snapshot > now_ms.saturating_add(snapshot_skew_ms)
        || snapshot_deadline <= snapshot
        || snapshot_deadline - snapshot > 300_000
        || session_deadline <= snapshot
    {
        return Err(PersonRequestRefusal::ExpiryBounds);
    }
    let effective_expiry_ms = jwt_expiry_ms.min(snapshot_deadline).min(session_deadline);
    if now_ms >= effective_expiry_ms {
        return Err(PersonRequestRefusal::Expired);
    }
    Ok(effective_expiry_ms)
}
