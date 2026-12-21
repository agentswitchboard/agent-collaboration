//! Link bearer checks, and which of them run before any issuer key is fetched.
use super::*;
use crate::IssuerKeyCache;
use crate::IssuerSignatureVerifier;
use crate::issuer_test_support::{TestIssuerCrypto, issuer_signature};
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_runtime_ports::{
    Clock, KeyFetchFailure, ProofJwk, RawJwks, SignatureValidity, SyncTime, VerifyFailure,
};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const NOW: i64 = 1_800_000_000;
const ISSUER: &str = "https://sign-in.example.invalid";
const WEB: &str = "https://sign-in.example.invalid/audiences/central-ws-web";
const CLI: &str = "https://sign-in.example.invalid/audiences/central-ws-cli";
const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000e001";

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(NOW * 1000)
    }
}

#[derive(Clone)]
struct NoProofs;
impl Es256Verification for NoProofs {
    async fn verify_es256(
        &self,
        _key: &ProofJwk,
        _signed: &[u8],
        _signature: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        // A link bearer carries no DPoP proof; nothing may call this.
        Ok(SignatureValidity::Invalid)
    }
}

struct CountedKeys {
    public: Vec<u8>,
    fetches: Arc<AtomicUsize>,
}
impl IssuerKeySource for CountedKeys {
    fn configured_source(&self) -> &str {
        "https://sign-in.example.invalid/api/auth/jwks"
    }
    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        Ok(RawJwks {
            body: serde_json::to_vec(&json!({"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{"kid":"019f0000-0000-7000-8000-00000000aa07","kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":URL_SAFE_NO_PAD.encode(&self.public)}]}))
            .unwrap(),
            cache_control: None,
        })
    }
}

struct Fixture {
    verifier: PersonProofVerifier<TestIssuerCrypto, NoProofs, CountedKeys>,
    key: PqdsaKeyPair,
    fetches: Arc<AtomicUsize>,
    organization: OrganizationId,
}

fn fixture() -> Fixture {
    let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[9; 32]).unwrap();
    let fetches = Arc::<AtomicUsize>::default();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let verifier = PersonProofVerifier::new(
        IssuerSignatureVerifier::new(
            TestIssuerCrypto,
            CountedKeys {
                public: key.public_key().as_ref().to_vec(),
                fetches: fetches.clone(),
            },
            Arc::<IssuerKeyCache>::default(),
            clock.clone(),
        ),
        NoProofs,
        clock,
        super::super::PersonRequestPolicy {
            issuer: ISSUER.into(),
            audience: "https://sign-in.example.invalid/audiences/central-admin".into(),
            public_origin: "https://central.example.invalid".into(),
        },
    );
    Fixture {
        verifier,
        key,
        fetches,
        organization: ORGANIZATION.to_owned().try_into().unwrap(),
    }
}

fn claims(client: PersonClientType) -> Value {
    json!({
        "iss":ISSUER, "aud":if client == PersonClientType::Web { WEB } else { CLI },
        "sub":"019f0000-0000-7000-8000-00000000e002", "sid":"019f0000-0000-7000-8000-00000000e003",
        "iat":NOW-1, "exp":NOW+59, "jti":"019f0000-0000-7000-8000-00000000e004",
        "token_profile":client.token_profile(), "organization_id":ORGANIZATION,
        "authorization_subject_id":"019f0000-0000-7000-8000-00000000e005",
        "person_revision":1, "organization_revision":1, "permission_policy_digest":"cae0eb3716ec9729e3f61674ef53306e0ac7119f626d93e01ec205fd79d30d7bd1dcede94530a6b1c094d6d2dacfd1089a99941ac76db009911a24011ad2bf4d",
        "permissions":["organization:view"], "session_expires_at_ms":(NOW+120)*1000,
        "authorization_snapshot_at_ms":NOW*1000, "authorization_snapshot_valid_until_ms":(NOW+100)*1000,
        "second_factor_at":null, "second_factor_method":null,
    })
}

fn sign(key: &PqdsaKeyPair, claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(
            &json!({"alg":"ML-DSA-65","typ":"at+jwt","kid":"019f0000-0000-7000-8000-00000000aa07"}),
        )
        .unwrap(),
    );
    let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
    let signed = format!("{header}.{claims}");
    format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(issuer_signature(key, &signed))
    )
}

fn expectation<'a>(fixture: &'a Fixture, client: PersonClientType) -> PersonLinkExpectation<'a> {
    PersonLinkExpectation {
        client_type: client,
        audience: if client == PersonClientType::Web {
            WEB
        } else {
            CLI
        },
        organization: &fixture.organization,
    }
}

#[tokio::test]
async fn link_token_refuses_legacy_policy_digest_before_key_fetch() {
    let fixture = fixture();
    let mut token = claims(PersonClientType::Cli);
    token["permission_policy_digest"] = json!("a".repeat(64));
    let result = fixture
        .verifier
        .verify_person_link(
            &sign(&fixture.key, &token),
            expectation(&fixture, PersonClientType::Cli),
        )
        .await;
    assert_eq!(result.unwrap_err(), PersonRequestRefusal::PersonClaims);
    assert_eq!(fixture.fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn each_client_route_admits_only_its_own_bearer() {
    let fixture = fixture();
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let checked = fixture
            .verifier
            .verify_person_link(
                &sign(&fixture.key, &claims(client)),
                expectation(&fixture, client),
            )
            .await
            .unwrap();
        assert_eq!(checked.facts().client_type, client);
        assert_eq!(
            checked.facts().session_id.to_string(),
            "019f0000-0000-7000-8000-00000000e003"
        );
        assert_eq!(checked.token_expires_at_ms(), (NOW + 59) * 1000);
        assert_eq!(
            checked.token_id().uuid().to_string(),
            "019f0000-0000-7000-8000-00000000e004"
        );
    }
    // A web bearer on the CLI route fails on its audience, before any key.
    let refused = fixture
        .verifier
        .verify_person_link(
            &sign(&fixture.key, &claims(PersonClientType::Web)),
            expectation(&fixture, PersonClientType::Cli),
        )
        .await;
    assert_eq!(refused.unwrap_err(), PersonRequestRefusal::Audience);
}

/// A bearer that can never be admitted is refused without an issuer key fetch.
#[tokio::test]
async fn claims_that_need_no_key_are_refused_before_any_fetch() {
    let mut cases: Vec<(&str, Value, PersonRequestRefusal)> = Vec::new();
    let base = claims(PersonClientType::Web);
    let mut with = |label, field: &str, value: Value, refusal| {
        let mut changed = base.clone();
        changed
            .as_object_mut()
            .unwrap()
            .insert(field.to_owned(), value);
        cases.push((label, changed, refusal));
    };
    with(
        "issuer",
        "iss",
        json!("https://elsewhere.invalid"),
        PersonRequestRefusal::Issuer,
    );
    with(
        "audience array",
        "aud",
        json!([WEB]),
        PersonRequestRefusal::PersonClaims,
    );
    with(
        "other audience",
        "aud",
        json!(CLI),
        PersonRequestRefusal::Audience,
    );
    with(
        "cli profile",
        "token_profile",
        json!("person-ws-cli"),
        PersonRequestRefusal::Profile,
    );
    with(
        "old profile",
        "token_profile",
        json!("person-link"),
        PersonRequestRefusal::Profile,
    );
    with(
        "organization",
        "organization_id",
        json!("019f0000-0000-7000-8000-00000000e0ff"),
        PersonRequestRefusal::OrganizationMismatch,
    );
    with("expired", "exp", json!(NOW), PersonRequestRefusal::Expired);
    with(
        "future",
        "iat",
        json!(NOW + 6),
        PersonRequestRefusal::PersonClaims,
    );
    with(
        "long life",
        "exp",
        json!(NOW + 60),
        PersonRequestRefusal::PersonClaims,
    );
    with(
        "session",
        "sid",
        json!("not-a-session"),
        PersonRequestRefusal::PersonClaims,
    );
    with(
        "jti",
        "jti",
        json!("019f0000-0000-4000-8000-00000000e004"),
        PersonRequestRefusal::PersonClaims,
    );
    let mut missing_session = base.clone();
    missing_session.as_object_mut().unwrap().remove("sid");
    cases.push((
        "no session",
        missing_session,
        PersonRequestRefusal::PersonClaims,
    ));
    let fixture = fixture();
    for (label, claims, refusal) in cases {
        let outcome = fixture
            .verifier
            .verify_person_link(
                &sign(&fixture.key, &claims),
                expectation(&fixture, PersonClientType::Web),
            )
            .await;
        assert_eq!(outcome.unwrap_err(), refusal, "{label}");
    }
    let short = format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(
            br#"{"alg":"ML-DSA-65","typ":"at+jwt","kid":"019f0000-0000-7000-8000-00000000aa07"}"#
        ),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&base).unwrap()),
        URL_SAFE_NO_PAD.encode([0_u8; 63]),
    );
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(&short, expectation(&fixture, PersonClientType::Web))
            .await
            .unwrap_err(),
        PersonRequestRefusal::TokenSignature
    );
    assert_eq!(fixture.fetches.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn issued_at_skew_is_five_seconds_and_a_forged_signature_still_fails() {
    let fixture = fixture();
    let mut skewed = claims(PersonClientType::Cli);
    let fields = skewed.as_object_mut().unwrap();
    fields.insert("iat".into(), json!(NOW + 5));
    fields.insert("exp".into(), json!(NOW + 30));
    fields.insert(
        "authorization_snapshot_at_ms".into(),
        json!((NOW + 5) * 1000),
    );
    fixture
        .verifier
        .verify_person_link(
            &sign(&fixture.key, &skewed),
            expectation(&fixture, PersonClientType::Cli),
        )
        .await
        .unwrap();
    skewed["authorization_snapshot_at_ms"] = json!((NOW + 5) * 1000 + 1);
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(
                &sign(&fixture.key, &skewed),
                expectation(&fixture, PersonClientType::Cli),
            )
            .await
            .unwrap_err(),
        PersonRequestRefusal::ExpiryBounds,
    );
    skewed["iat"] = json!(NOW + 6);
    skewed["authorization_snapshot_at_ms"] = json!((NOW + 6) * 1000);
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(
                &sign(&fixture.key, &skewed),
                expectation(&fixture, PersonClientType::Cli),
            )
            .await
            .unwrap_err(),
        PersonRequestRefusal::PersonClaims,
    );
    let other = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[3; 32]).unwrap();
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(
                &sign(&other, &claims(PersonClientType::Cli)),
                expectation(&fixture, PersonClientType::Cli),
            )
            .await
            .unwrap_err(),
        PersonRequestRefusal::TokenSignature
    );
}

#[tokio::test]
async fn gateway_profile_binds_a_machine_only_on_the_cli_route() {
    let fixture = fixture();
    let mut gateway = claims(PersonClientType::Cli);
    gateway["token_profile"] = json!("person-ws-tui-gateway");
    let machine = "019a3dce-2000-7000-8000-000000000004";
    let cli = expectation(&fixture, PersonClientType::Cli);
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(&sign(&fixture.key, &gateway), cli)
            .await
            .unwrap_err(),
        PersonRequestRefusal::PersonClaims
    );
    gateway["target_machine_id"] = json!(machine);
    let checked = fixture
        .verifier
        .verify_person_link(&sign(&fixture.key, &gateway), cli)
        .await
        .unwrap();
    assert_eq!(
        checked.facts().client_type.token_profile(),
        "person-ws-tui-gateway"
    );
    assert_eq!(
        checked.facts().target_machine_id.as_ref().unwrap().as_str(),
        machine
    );
    gateway["aud"] = json!(WEB);
    assert_eq!(
        fixture
            .verifier
            .verify_person_link(
                &sign(&fixture.key, &gateway),
                expectation(&fixture, PersonClientType::Web)
            )
            .await
            .unwrap_err(),
        PersonRequestRefusal::Profile
    );
    for client in [PersonClientType::Web, PersonClientType::Cli] {
        let mut other = claims(client);
        other["target_machine_id"] = json!(machine);
        assert_eq!(
            fixture
                .verifier
                .verify_person_link(&sign(&fixture.key, &other), expectation(&fixture, client))
                .await
                .unwrap_err(),
            PersonRequestRefusal::PersonClaims
        );
    }
}

#[tokio::test]
async fn invalid_issuer_and_proof_headers_are_refused_without_a_key_fetch() {
    let fixture = fixture();
    let token = sign(&fixture.key, &claims(PersonClientType::Web));
    let proof = |alg: &str, typ: &str| {
        let jwk = json!({"kty":"EC","crv":"P-256","x":URL_SAFE_NO_PAD.encode([1;32]),"y":URL_SAFE_NO_PAD.encode([2;32])});
        let head = URL_SAFE_NO_PAD.encode(json!({"typ":typ,"alg":alg,"jwk":jwk}).to_string());
        format!("{head}.e30.AA")
    };
    let admin = |token: &str| format!("DPoP {token}");
    for (bad, reason) in [
        (
            proof("EdDSA", "dpop+jwt"),
            PersonRequestRefusal::UnsupportedHeader,
        ),
        (
            proof("ES256", "JWT"),
            PersonRequestRefusal::UnsupportedHeader,
        ),
        ("malformed".into(), PersonRequestRefusal::MalformedJwt),
    ] {
        assert_eq!(
            fixture
                .verifier
                .verify("/admin", "POST", &admin(&token), &bad)
                .await
                .unwrap_err(),
            reason
        );
    }
    let (_, rest) = token.split_once('.').unwrap();
    for (alg, kid) in [
        ("EdDSA", "019f0000-0000-7000-8000-00000000aa07"),
        ("ML-DSA-65", "legacy"),
    ] {
        let head = URL_SAFE_NO_PAD.encode(json!({"alg":alg,"kid":kid,"typ":"at+jwt"}).to_string());
        let bad = format!("{head}.{rest}");
        assert_eq!(
            fixture
                .verifier
                .verify_person_link(&bad, expectation(&fixture, PersonClientType::Web))
                .await
                .unwrap_err(),
            PersonRequestRefusal::UnsupportedHeader
        );
        assert_eq!(
            fixture
                .verifier
                .verify("/admin", "POST", &admin(&bad), &proof("ES256", "dpop+jwt"))
                .await
                .unwrap_err(),
            PersonRequestRefusal::UnsupportedHeader
        );
    }
    assert_eq!(fixture.fetches.load(Ordering::SeqCst), 0);
}
