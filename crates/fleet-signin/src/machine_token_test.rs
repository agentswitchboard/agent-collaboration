use super::*;
use crate::IssuerKeyCache;
use crate::issuer_test_support::{TestIssuerCrypto, issuer_signature};
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use fleet_runtime_ports::SyncTime;
use fleet_runtime_ports::{KeyFetchFailure, RawJwks};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

const ID: &str = "018f0000-0000-7000-8000-000000000001";
const NOW: i64 = 1_800_000_000;
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

fn organization() -> OrganizationId {
    OrganizationId::try_from(ID.to_owned()).unwrap()
}

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(NOW * 1000)
    }
}
struct KeySource {
    public: Vec<u8>,
    unavailable: bool,
    calls: Arc<AtomicUsize>,
}
impl IssuerKeySource for KeySource {
    fn configured_source(&self) -> &str {
        "https://issuer.invalid/keys"
    }
    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unavailable {
            return Err(KeyFetchFailure::Unreachable);
        }
        Ok(RawJwks { body: serde_json::to_vec(&json!({"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{"kid":"019f0000-0000-7000-8000-00000000aa07", "kty":"AKP","alg":"ML-DSA-65","use":"sig","pub": URL_SAFE_NO_PAD.encode(&self.public)}]})).unwrap(), cache_control: None })
    }
}
fn fixture(
    unavailable: bool,
) -> (
    MachineTokenVerifier<TestIssuerCrypto, KeySource>,
    PqdsaKeyPair,
) {
    fixture_with_fetch_count(unavailable, Arc::default())
}

fn fixture_with_fetch_count(
    unavailable: bool,
    calls: Arc<AtomicUsize>,
) -> (
    MachineTokenVerifier<TestIssuerCrypto, KeySource>,
    PqdsaKeyPair,
) {
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32]).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let signatures = IssuerSignatureVerifier::new(
        TestIssuerCrypto,
        KeySource {
            public: key.public_key().as_ref().to_vec(),
            unavailable,
            calls,
        },
        Arc::<IssuerKeyCache>::default(),
        clock.clone(),
    );
    (
        MachineTokenVerifier::new(
            signatures,
            clock,
            MachineTokenPolicy {
                issuer: "issuer".into(),
                audience: "machine".into(),
            },
        ),
        key,
    )
}

#[tokio::test]
async fn cheap_machine_token_refusals_do_not_fetch_issuer_keys() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (verifier, key) = fixture_with_fetch_count(false, calls.clone());
    let valid = token(&key, claims());
    let (signed, _) = valid.rsplit_once('.').unwrap();
    let mut wrong_audience = claims();
    wrong_audience["aud"] = json!("unrelated-audience");
    let mut expired = claims();
    expired["iat"] = json!(NOW - 600);
    expired["exp"] = json!(NOW - 60);
    for (name, token) in [
        (
            "legacy",
            sign(
                &key,
                json!({"typ":"at+jwt","alg":"EdDSA","kid":"019f0000-0000-7000-8000-00000000aa07"}),
                claims(),
            ),
        ),
        (
            "invalid kid",
            sign(
                &key,
                json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"legacy"}),
                claims(),
            ),
        ),
        ("short signature", format!("{signed}.AA")),
        ("wrong audience", token(&key, wrong_audience)),
        ("expired", token(&key, expired)),
    ] {
        assert_eq!(
            verifier.verify(&token, Some(&organization())).await,
            Err(MachineTokenRefusal::Rejected),
            "{name}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0, "{name}");
    }
    let other =
        OrganizationId::try_from("019a61bb-0000-7000-8000-000000000099".to_owned()).unwrap();
    assert_eq!(
        verifier.verify(&valid, Some(&other)).await,
        Err(MachineTokenRefusal::WrongOrganization)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0, "wrong organization");
    assert!(verifier.verify(&valid, Some(&organization())).await.is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1, "valid machine token");
}
fn claims() -> Value {
    json!({"iss":"issuer", "aud":"machine", "iat":NOW, "exp":NOW+600, "grant_expires_at":NOW+300, "organization_id":ID, "client_id":ID, "azp":ID, "principal":{"kind":"machine", "machine_id":ID, "enrollment_id":ID}, "sub":"ignored", "extension":true})
}
fn sign(key: &PqdsaKeyPair, header: Value, claims: Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
    let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
    let signed = format!("{header}.{claims}");
    format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(issuer_signature(key, &signed))
    )
}
fn token(key: &PqdsaKeyPair, claims: Value) -> String {
    sign(
        key,
        json!({"alg":"ML-DSA-65", "typ":"at+jwt", "kid":"019f0000-0000-7000-8000-00000000aa07"}),
        claims,
    )
}

#[test]
fn machine_wire_omits_reader_only_claims_and_rejects_any_workspace_claim() {
    let mut accepted = claims();
    accepted["sid"] = Value::Null;

    let decoded = serde_json::from_value::<MachineAccessTokenClaims>(accepted.clone()).unwrap();
    let mut produced = claims();
    for ignored_claim in ["sub", "extension"] {
        produced.as_object_mut().unwrap().remove(ignored_claim);
    }
    assert_eq!(serde_json::to_value(decoded).unwrap(), produced);
    assert!(serde_json::from_value::<MachineAccessTokenClaims>(produced).is_ok());

    for workspace in [Value::Null, json!(ID)] {
        accepted["workspace_id"] = workspace;
        let error = serde_json::from_value::<MachineAccessTokenClaims>(accepted.clone())
            .err()
            .unwrap();
        assert!(error.to_string().contains("workspace_id is forbidden"));
    }
}

#[test]
fn machine_wire_times_decode_as_safe_integer_seconds() {
    for field in ["iat", "exp", "grant_expires_at"] {
        let mut specimen = claims();
        specimen[field] = json!(MAX_SAFE_INTEGER);
        let decoded = serde_json::from_value::<MachineAccessTokenClaims>(specimen.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()[field],
            specimen[field]
        );

        for invalid in [json!(-1), json!(MAX_SAFE_INTEGER + 1), json!(1.5)] {
            specimen[field] = invalid;
            assert!(serde_json::from_value::<MachineAccessTokenClaims>(specimen.clone()).is_err());
        }
    }
}

#[tokio::test]
async fn signed_machine_token_returns_identity_and_the_earliest_deadline() {
    let (verifier, key) = fixture(false);
    let verified = verifier
        .verify(&token(&key, claims()), Some(&organization()))
        .await
        .unwrap();
    assert_eq!(verified.organization_id().as_str(), ID);
    assert_eq!(verified.machine_id().as_str(), ID);
    assert_eq!(verified.enrollment_id().as_str(), ID);
    assert_eq!(verified.client_id().as_str(), ID);
    assert_eq!(verified.effective_expires_at(), UnixSeconds(NOW + 300));
}

#[tokio::test]
async fn rejects_wrong_profile_ids_and_grant_without_leeway() {
    let (verifier, key) = fixture(false);
    let mut invalid = Vec::new();
    for (field, value) in [
        ("aud", json!(["machine"])),
        ("iss", json!("other")),
        ("client_id", json!("bad")),
        ("azp", json!("bad")),
        ("grant_expires_at", json!(NOW)),
        ("iat", json!(NOW + 61)),
        ("exp", json!(NOW - 60)),
        ("exp", json!(NOW + 601)),
        ("workspace_id", Value::Null),
        ("sid", json!("session")),
        ("iat", json!(-1)),
        ("exp", json!(MAX_SAFE_INTEGER)),
    ] {
        let mut claim = claims();
        claim[field] = value;
        invalid.push(claim);
    }
    let mut principal = claims();
    principal["principal"]["extra"] = json!(true);
    invalid.push(principal);
    let mut machine_id = claims();
    machine_id["principal"]["machine_id"] = json!("legacy");
    invalid.push(machine_id);
    let mut wrong_client = claims();
    let other_client = json!("019a61bb-0000-7000-8000-000000000099");
    wrong_client["client_id"] = other_client.clone();
    wrong_client["azp"] = other_client;
    invalid.push(wrong_client);
    for claim in invalid {
        assert_eq!(
            verifier
                .verify(&token(&key, claim), Some(&organization()))
                .await,
            Err(MachineTokenRefusal::Rejected)
        );
    }
    let mut null_sid = claims();
    null_sid["sid"] = Value::Null;
    assert!(
        verifier
            .verify(&token(&key, null_sid), Some(&organization()))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn rejects_tampered_signatures_and_distinguishes_unavailable_keys() {
    let (verifier, key) = fixture(false);
    let other_key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[8; 32]).unwrap();
    assert_eq!(
        verifier
            .verify(&token(&other_key, claims()), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Rejected)
    );
    assert_eq!(
        verifier
            .verify(
                &sign(
                    &key,
                    json!({"alg":"ML-DSA-65", "typ":"JWT", "kid":"019f0000-0000-7000-8000-00000000aa07"}),
                    claims()
                ),
                Some(&organization())
            )
            .await,
        Err(MachineTokenRefusal::Rejected)
    );
    let (unavailable, _) = fixture(true);
    assert_eq!(
        unavailable
            .verify(&token(&key, claims()), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Unavailable)
    );
}

#[tokio::test]
async fn token_expiry_has_sixty_seconds_leeway_but_grant_expiry_does_not() {
    let (verifier, key) = fixture(false);
    let mut claim = claims();
    claim["iat"] = json!(NOW - 600);
    claim["exp"] = json!(NOW - 59);
    claim["grant_expires_at"] = json!(NOW + 30);
    let checked = verifier
        .verify(&token(&key, claim.clone()), Some(&organization()))
        .await
        .unwrap();
    assert_eq!(checked.effective_expires_at(), UnixSeconds(NOW + 1));
    claim["exp"] = json!(NOW - 60);
    assert_eq!(
        verifier
            .verify(&token(&key, claim.clone()), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Rejected)
    );
    claim["exp"] = json!(NOW + 60);
    claim["grant_expires_at"] = json!(NOW);
    assert_eq!(
        verifier
            .verify(&token(&key, claim), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Rejected)
    );
}

#[tokio::test]
async fn accepts_exact_issued_at_and_lifetime_limits_but_rejects_bad_headers() {
    let (verifier, key) = fixture(false);
    let mut claim = claims();
    claim["iat"] = json!(NOW + 60);
    claim["exp"] = json!(NOW + 660);
    assert!(
        verifier
            .verify(&token(&key, claim), Some(&organization()))
            .await
            .is_ok()
    );
    for header in [
        json!({"alg":"none", "typ":"at+jwt", "kid":"019f0000-0000-7000-8000-00000000aa07"}),
        json!({"alg":"ML-DSA-65", "kid":"019f0000-0000-7000-8000-00000000aa07"}),
        json!({"alg":"ML-DSA-65", "typ":"at+jwt", "kid":""}),
        json!({"alg":"ML-DSA-65", "typ":"at+jwt", "kid":"unknown"}),
    ] {
        assert_eq!(
            verifier
                .verify(&sign(&key, header, claims()), Some(&organization()))
                .await,
            Err(MachineTokenRefusal::Rejected)
        );
    }
}

#[tokio::test]
async fn wrong_issuer_is_rejected_before_fetch_and_empty_policy_is_unavailable() {
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32]).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let calls = Arc::new(AtomicUsize::new(0));
    let signatures = IssuerSignatureVerifier::new(
        TestIssuerCrypto,
        KeySource {
            public: key.public_key().as_ref().to_vec(),
            unavailable: false,
            calls: calls.clone(),
        },
        Arc::<IssuerKeyCache>::default(),
        clock.clone(),
    );
    let mut verifier = MachineTokenVerifier::new(
        signatures,
        clock,
        MachineTokenPolicy {
            issuer: "issuer".into(),
            audience: "machine".into(),
        },
    );
    let mut wrong_issuer = claims();
    wrong_issuer["iss"] = json!("other");
    assert_eq!(
        verifier
            .verify(&token(&key, wrong_issuer), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Rejected)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    verifier.policy.audience.clear();
    assert_eq!(
        verifier
            .verify(&token(&key, claims()), Some(&organization()))
            .await,
        Err(MachineTokenRefusal::Unavailable)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn duplicate_private_claim_is_rejected_even_when_both_values_match() {
    let (verifier, key) = fixture(false);
    let encoded_header = URL_SAFE_NO_PAD.encode(
        br#"{"alg":"ML-DSA-65","typ":"at+jwt","kid":"019f0000-0000-7000-8000-00000000aa07"}"#,
    );
    let claim_body = serde_json::to_string(&claims()).unwrap();
    let duplicate = format!(
        "{{\"organization_id\":\"{ID}\",{}",
        claim_body.strip_prefix('{').unwrap()
    );
    let encoded_claims = URL_SAFE_NO_PAD.encode(duplicate);
    let signed = format!("{encoded_header}.{encoded_claims}");
    let token = format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(issuer_signature(&key, &signed))
    );
    assert_eq!(
        verifier.verify(&token, Some(&organization())).await,
        Err(MachineTokenRefusal::Rejected)
    );
}

#[test]
fn effective_deadline_must_fit_in_safe_milliseconds() {
    let policy = MachineTokenPolicy {
        issuer: "issuer".into(),
        audience: "machine".into(),
    };
    let limit = MAX_SAFE_INTEGER / 1000;
    let mut claim = claims();
    claim["iat"] = json!(limit - MACHINE_TOKEN_LIFETIME_SECONDS);
    claim["exp"] = json!(limit);
    claim["grant_expires_at"] = json!(limit);
    assert_eq!(
        serde_json::from_value::<MachineAccessTokenClaims>(claim.clone())
            .unwrap()
            .validate(&policy, limit - MACHINE_TOKEN_LIFETIME_SECONDS)
            .unwrap()
            .effective_expires_at(),
        UnixSeconds(limit)
    );
    claim["grant_expires_at"] = json!(limit + 1);
    assert_eq!(
        serde_json::from_value::<MachineAccessTokenClaims>(claim)
            .unwrap()
            .validate(&policy, limit - MACHINE_TOKEN_LIFETIME_SECONDS),
        Err(MachineTokenRefusal::Rejected)
    );
}
