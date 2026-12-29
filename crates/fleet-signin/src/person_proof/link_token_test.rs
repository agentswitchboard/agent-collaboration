//! Link bearer checks, and which of them run before any issuer key is fetched.
use super::*;
use crate::IssuerKeyCache;
use crate::IssuerSignatureVerifier;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use fleet_runtime_ports::{
    Clock, KeyFetchFailure, ProofJwk, RawJwks, SignatureValidity, SyncTime, VerifyFailure,
};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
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
struct RingVerifier;
impl Ed25519Verification for RingVerifier {
    async fn verify_ed25519(
        &self,
        key: &[u8],
        signed: &[u8],
        signature: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ED25519, key)
                .verify(signed, signature)
                .is_ok()
            {
                SignatureValidity::Valid
            } else {
                SignatureValidity::Invalid
            },
        )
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
            body: serde_json::to_vec(&json!({"keys":[{"kid":"key","kty":"OKP","crv":"Ed25519",
                "x":URL_SAFE_NO_PAD.encode(&self.public)}]}))
            .unwrap(),
            cache_control: None,
        })
    }
}

struct Fixture {
    verifier: PersonProofVerifier<RingVerifier, NoProofs, CountedKeys>,
    key: Ed25519KeyPair,
    fetches: Arc<AtomicUsize>,
    organization: OrganizationId,
}

fn fixture() -> Fixture {
    let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    let fetches = Arc::<AtomicUsize>::default();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock);
    let verifier = PersonProofVerifier::new(
        IssuerSignatureVerifier::new(
            RingVerifier,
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
        "person_revision":1, "organization_revision":1, "permission_policy_digest":"policy",
        "permissions":["organization:view"], "session_expires_at_ms":(NOW+120)*1000,
        "authorization_snapshot_at_ms":NOW*1000, "authorization_snapshot_valid_until_ms":(NOW+100)*1000,
        "second_factor_at":null, "second_factor_method":null,
    })
}

fn sign(key: &Ed25519KeyPair, claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&json!({"alg":"EdDSA","typ":"at+jwt","kid":"key"})).unwrap());
    let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap());
    let signed = format!("{header}.{claims}");
    format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(key.sign(signed.as_bytes()).as_ref())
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
        URL_SAFE_NO_PAD.encode(br#"{"alg":"EdDSA","typ":"at+jwt","kid":"key"}"#),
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
    let other = Ed25519KeyPair::from_seed_unchecked(&[3; 32]).unwrap();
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
async fn snapshot_limits_follow_the_signed_profile_on_each_route() {
    use PersonClientType::{Cli, TuiGateway, Web};
    let fixture = fixture();
    for (client, minutes, allowed) in [
        (Web, 60, true),
        (Web, 61, false),
        (Cli, 5, true),
        (Cli, 6, false),
        (TuiGateway, 5, true),
        (TuiGateway, 6, false),
    ] {
        let mut bearer = claims(client);
        bearer["authorization_snapshot_valid_until_ms"] = json!((NOW + minutes * 60) * 1000);
        bearer["session_expires_at_ms"] = json!((NOW + 7200) * 1000);
        let route = if client == TuiGateway {
            bearer["target_machine_id"] = json!("019a3dce-2000-7000-8000-000000000004");
            Cli
        } else {
            client
        };
        let verified = fixture
            .verifier
            .verify_person_link(&sign(&fixture.key, &bearer), expectation(&fixture, route))
            .await;
        if allowed {
            let checked = verified.unwrap();
            assert_eq!(checked.facts().client_type, client);
            assert_eq!(checked.upgrade_expires_at_ms(), (NOW + 59) * 1000);
        } else {
            assert_eq!(verified.unwrap_err(), PersonRequestRefusal::ExpiryBounds);
        }
    }
}
