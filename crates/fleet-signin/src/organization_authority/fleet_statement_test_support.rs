use super::{
    FleetOrganizationStatementTrust, FleetOrganizationStatementVerifier,
    VerifiedFleetOrganizationStatement,
};
use crate::IssuerKeyCache;
use crate::issuer_test_support::{TestIssuerCrypto, issuer_signature};
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, SyncTime};
use fleet_runtime_ports::{IssuerKeySource, KeyFetchFailure, RawJwks};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

pub(crate) const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000ab01";
pub(crate) const FOREIGN_ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000ab02";
const NOW: i64 = 1_800_000_000_000;

pub(crate) struct ControlledClock(pub(crate) AtomicI64);
impl Clock for ControlledClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

pub(crate) struct FixtureKeys(pub(crate) Arc<std::sync::atomic::AtomicUsize>);
impl IssuerKeySource for FixtureKeys {
    fn configured_source(&self) -> &str {
        "https://sign-in.example.invalid/api/auth/jwks"
    }
    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let key = signing_key();
        let next_key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[8; 32])
            .map_err(|_| KeyFetchFailure::Unreachable)?;
        Ok(RawJwks {
            body: serde_json::to_vec(&json!({"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{
                "kid":"019f0000-0000-7000-8000-00000000aa07", "kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":URL_SAFE_NO_PAD.encode(key.public_key().as_ref())
            }, {
                "kid":"019f0000-0000-7000-8000-00000000aa08", "kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":URL_SAFE_NO_PAD.encode(next_key.public_key().as_ref())
            }]}))
            .map_err(|_| KeyFetchFailure::Unreachable)?,
            cache_control: None,
        })
    }
}

pub(crate) fn signing_key() -> PqdsaKeyPair {
    // Public test fixture only: never a deployment/private-user signing key.
    PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32]).unwrap()
}

pub(crate) fn claims() -> Value {
    serde_json::from_str(include_str!(
        "../../tests/fixtures/fleet_organization_statement.json"
    ))
    .unwrap()
}
pub(crate) fn header() -> Value {
    json!({"typ":"fleet-organization-stamp+jwt", "alg":"ML-DSA-65", "kid":"019f0000-0000-7000-8000-00000000aa07"})
}

pub(crate) fn signed_statement(header: &Value, claims: &Value) -> String {
    let key = if header.get("kid").and_then(Value::as_str)
        == Some("019f0000-0000-7000-8000-00000000aa08")
    {
        PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[8; 32]).unwrap()
    } else {
        signing_key()
    };
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(header).unwrap()),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
    );
    format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(issuer_signature(&key, &signed))
    )
}

pub(crate) fn verifier() -> (
    FleetOrganizationStatementVerifier<TestIssuerCrypto, FixtureKeys>,
    Arc<ControlledClock>,
) {
    counted_verifier(Arc::default())
}

pub(crate) fn counted_verifier(
    fetches: Arc<std::sync::atomic::AtomicUsize>,
) -> (
    FleetOrganizationStatementVerifier<TestIssuerCrypto, FixtureKeys>,
    Arc<ControlledClock>,
) {
    let clock = Arc::new(ControlledClock(AtomicI64::new(NOW)));
    let trust = FleetOrganizationStatementTrust::new(
        "https://sign-in.example.invalid".into(),
        "https://central.example.invalid/identity".into(),
        organization(ORGANIZATION),
    )
    .unwrap();
    (
        FleetOrganizationStatementVerifier::new(
            TestIssuerCrypto,
            FixtureKeys(fetches),
            Arc::new(IssuerKeyCache::default()),
            clock.clone(),
            trust,
        ),
        clock,
    )
}

pub(crate) fn organization(value: &str) -> OrganizationId {
    value.to_owned().try_into().unwrap()
}

pub(crate) async fn verified_foreign_organization(
    compact: &str,
) -> VerifiedFleetOrganizationStatement {
    let trust = FleetOrganizationStatementTrust::new(
        "https://sign-in.example.invalid".into(),
        "https://central.example.invalid/identity".into(),
        organization(FOREIGN_ORGANIZATION),
    )
    .unwrap();
    FleetOrganizationStatementVerifier::new(
        TestIssuerCrypto,
        FixtureKeys(Default::default()),
        Arc::default(),
        Arc::new(ControlledClock(AtomicI64::new(NOW))),
        trust,
    )
    .verify(compact)
    .await
    .unwrap()
}
