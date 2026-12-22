use super::*;
use crate::IssuerKeyCache;
use fleet_runtime_ports::{KeyFetchFailure, RawJwks, SyncTime, VerifyFailure};
use hegel::generators as gs;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

const ORG: &str = "019f0000-0000-7000-8000-00000000c701";
const SPACE: &str = "019f0000-0000-7000-8000-00000000c702";
const ID: &str = "019f0000-0000-7000-8000-00000000c703";
const OTHER: &str = "019f0000-0000-7000-8000-00000000c704";
const ISSUER: &str = "https://signin.example.invalid";
const NOW: i64 = 1_900_000_000;

struct TestClock(AtomicI64);
impl Clock for TestClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst) * 1000)
    }
}

struct TestKeys {
    fetches: Arc<AtomicUsize>,
    clock: Arc<TestClock>,
    receipt: Option<i64>,
    jwks: Value,
}

impl IssuerKeySource for TestKeys {
    fn configured_source(&self) -> &str {
        "https://signin.example.invalid/keys"
    }

    async fn fetch_issuer_keys(&self) -> Result<RawJwks, KeyFetchFailure> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        self.clock.0.store(
            self.receipt.ok_or(KeyFetchFailure::Unreachable)?,
            Ordering::SeqCst,
        );
        Ok(RawJwks {
            body: serde_json::to_vec(&self.jwks).unwrap(),
            cache_control: None,
        })
    }
}

#[derive(Clone)]
struct TestCrypto;
impl Ed25519Verification for TestCrypto {
    async fn verify_ed25519(
        &self,
        public: &[u8],
        signed: &[u8],
        signature: &[u8],
    ) -> Result<SignatureValidity, VerifyFailure> {
        Ok(
            if UnparsedPublicKey::new(&ED25519, public)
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

fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

fn header() -> Value {
    json!({"typ":"at+jwt","alg":"EdDSA","kid":"portal"})
}

fn claims() -> Value {
    json!({"iss":ISSUER,"aud":"switchboard-mcp-portal","token_profile":"mcp-portal-caller",
        "organization_id":ORG,"workspace_id":SPACE,"iat":NOW,"exp":NOW+300,"jti":OTHER,
        "sub":format!("person:{ID}"),"caller":{"kind":"person","person_id":ID}})
}

fn sign(header: &Value, claims: &Value) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(key().sign(input.as_bytes()).as_ref())
    )
}

async fn verify(
    token: &str,
    receipt: Option<i64>,
    expected_fetches: usize,
) -> Result<VerifiedMcpPortalToken, McpPortalTokenRefusal> {
    verify_for_issuer(token, receipt, expected_fetches, ISSUER).await
}

async fn verify_for_issuer(
    token: &str,
    receipt: Option<i64>,
    expected_fetches: usize,
    issuer: &str,
) -> Result<VerifiedMcpPortalToken, McpPortalTokenRefusal> {
    let clock = Arc::new(TestClock(AtomicI64::new(NOW)));
    let fetches = Arc::new(AtomicUsize::new(0));
    let source = TestKeys {
        fetches: fetches.clone(),
        clock: clock.clone(),
        receipt,
        jwks: json!({"keys":[{"kid":"portal","kty":"OKP","crv":"Ed25519","x":URL_SAFE_NO_PAD.encode(key().public_key().as_ref())}]}),
    };
    let signatures = IssuerSignatureVerifier::new(
        TestCrypto,
        source,
        Arc::<IssuerKeyCache>::default(),
        clock.clone(),
    );
    let verifier = McpPortalTokenVerifier::new(signatures, clock, issuer.into());
    let outcome = verifier
        .verify(
            token,
            &ORG.to_owned().try_into().unwrap(),
            &SPACE.parse().unwrap(),
        )
        .await;
    assert_eq!(fetches.load(Ordering::SeqCst), expected_fetches);
    outcome
}

#[tokio::test]
async fn issuer_must_be_configured_and_a_url_even_on_an_exact_match() {
    for (issuer, reason) in [
        ("", McpPortalTokenRefusal::Unconfigured),
        ("issuer", McpPortalTokenRefusal::Rejected),
    ] {
        let mut payload = claims();
        payload["iss"] = json!(issuer);
        assert_eq!(
            verify_for_issuer(&sign(&header(), &payload), None, 0, issuer).await,
            Err(reason)
        );
    }
}

#[tokio::test]
async fn all_three_caller_kinds_preserve_the_signed_principal() {
    for (caller, subject, expected) in [
        (
            json!({"kind":"person","person_id":ID}),
            "person",
            McpPortalCallerClaim::Person {
                person_id: ID.parse().unwrap(),
            },
        ),
        (
            json!({"kind":"workspace_bot","bot_id":ID}),
            "workspace_bot",
            McpPortalCallerClaim::WorkspaceBot {
                bot_id: ID.parse().unwrap(),
            },
        ),
        (
            json!({"kind":"machine_session","central_session_id":ID,"machine_id":OTHER}),
            "machine_session",
            McpPortalCallerClaim::MachineSession {
                central_session_id: ID.parse().unwrap(),
                machine_id: OTHER.parse().unwrap(),
                router_run_id: None,
            },
        ),
        (
            json!({"kind":"machine_session","central_session_id":ID,"machine_id":OTHER,"router_run_id":SPACE}),
            "machine_session",
            McpPortalCallerClaim::MachineSession {
                central_session_id: ID.parse().unwrap(),
                machine_id: OTHER.parse().unwrap(),
                router_run_id: Some(SPACE.parse().unwrap()),
            },
        ),
    ] {
        let mut payload = claims();
        payload["caller"] = caller;
        payload["sub"] = json!(format!("{subject}:{ID}"));
        let verified = verify(&sign(&header(), &payload), Some(NOW), 1)
            .await
            .unwrap();
        assert_eq!(verified.workspace_id().as_str(), SPACE);
        assert_eq!(verified.expires_at(), UnixSeconds(NOW + 300));
        assert_eq!(verified.into_caller(), expected);
        payload["sub"] = json!(format!("{subject}:{OTHER}"));
        assert_eq!(
            verify(&sign(&header(), &payload), None, 0).await,
            Err(McpPortalTokenRefusal::Rejected)
        );
    }
}

#[tokio::test]
async fn invalid_profile_and_tenancy_never_consult_keys() {
    use McpPortalTokenRefusal::{Rejected, WrongOrganization, WrongWorkspace};
    for (field, value, reason) in [
        ("iss", json!("https://other.invalid"), Rejected),
        ("aud", json!(["switchboard-mcp-portal"]), Rejected),
        ("aud", json!("switchboard-mcp-connect"), Rejected),
        ("token_profile", json!("mcp-connect-grant"), Rejected),
        ("organization_id", json!(OTHER), WrongOrganization),
        ("workspace_id", json!(OTHER), WrongWorkspace),
        ("jti", json!(OTHER.to_uppercase()), Rejected),
        ("jti", json!(OTHER.replace("-7000-", "-4000-")), Rejected),
        ("jti", json!(OTHER.replace("-8000-", "-0000-")), Rejected),
        ("iat", json!(-1), Rejected),
        ("iat", json!(NOW + 6), Rejected),
        ("exp", json!(NOW + 301), Rejected),
        ("exp", json!(NOW), Rejected),
        ("exp", json!(9_007_199_254_740_992_i64), Rejected),
        ("extra", json!(true), Rejected),
        (
            "caller",
            json!({"kind":"person","person_id":ID,"bot_id":ID}),
            Rejected,
        ),
    ] {
        let mut payload = claims();
        payload[field] = value;
        assert_eq!(
            verify(&sign(&header(), &payload), None, 0).await,
            Err(reason),
            "{field}"
        );
    }
    let mut payload = claims();
    payload["sub"] = json!(format!("machine_session:{ID}"));
    payload["caller"] = json!({"kind":"machine_session","central_session_id":ID,"machine_id":OTHER,"router_run_id":null});
    assert_eq!(
        verify(&sign(&header(), &payload), None, 0).await,
        Err(Rejected)
    );
}

#[tokio::test]
async fn malformed_compact_or_header_does_not_fetch() {
    let token = sign(&header(), &claims());
    let (input, signature) = token.rsplit_once('.').unwrap();
    let (head, body) = input.split_once('.').unwrap();
    for invalid in [
        format!("pcv1.{token}"),
        format!("pcv2.{token}"),
        format!("{token}."),
        input.to_owned(),
        format!("{head}=.{body}.{signature}"),
        format!("{head}.{body}=.{signature}"),
        format!("{token}="),
        format!("{input}.{}", URL_SAFE_NO_PAD.encode([1; 63])),
        format!("{input}.{}", URL_SAFE_NO_PAD.encode([1; 65])),
    ] {
        assert_eq!(
            verify(&invalid, None, 0).await,
            Err(McpPortalTokenRefusal::Rejected)
        );
    }
    for (field, value) in [("typ", "JWT"), ("alg", "RS256"), ("kid", "")] {
        let mut bad = header();
        bad[field] = json!(value);
        assert_eq!(
            verify(&sign(&bad, &claims()), None, 0).await,
            Err(McpPortalTokenRefusal::Rejected)
        );
    }
    let mut huge = header();
    huge["kid"] = json!("a".repeat(16_384));
    assert_eq!(
        verify(&sign(&huge, &claims()), None, 0).await,
        Err(McpPortalTokenRefusal::Rejected)
    );
}

#[tokio::test]
async fn signature_outage_and_expiry_during_fetch_are_distinct() {
    use McpPortalTokenRefusal::{Rejected, Unavailable};
    let token = sign(&header(), &claims());
    let (input, _) = token.rsplit_once('.').unwrap();
    let forged = format!("{input}.{}", URL_SAFE_NO_PAD.encode([0; 64]));
    assert_eq!(verify(&forged, Some(NOW), 1).await, Err(Rejected));
    assert_eq!(verify(&token, None, 1).await, Err(Unavailable));
    assert_eq!(verify(&token, Some(NOW + 300), 1).await, Err(Rejected));
    assert!(verify(&token, Some(NOW + 299), 1).await.is_ok());
}

fn check_window(issued: i64, duration: i64, age: i64) -> &'static str {
    let expected = (1..=300).contains(&duration) && (-5..duration).contains(&age);
    let actual = valid_window(
        UnixSeconds(issued),
        UnixSeconds(issued + duration),
        issued + age,
    );
    assert_eq!(
        actual, expected,
        "issued={issued} duration={duration} age={age}"
    );
    match (duration, age) {
        (..=0, _) => "nonpositive",
        (301.., _) => "overlong",
        (_, ..=-6) => "future",
        (_, -5) => "skew limit",
        (d, a) if a >= d => "expired",
        (d, a) if a == d - 1 => "last second",
        _ => "inside",
    }
}

#[test]
fn issued_at_and_expiry_define_a_bounded_acceptance_window() {
    use std::collections::BTreeMap;

    const CASES: u64 = 600;
    const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

    // Absolute endpoint pins are outside both campaign counts.
    assert!(valid_window(UnixSeconds(0), UnixSeconds(1), 0));
    assert!(!valid_window(UnixSeconds(0), UnixSeconds(1), 1));
    let latest_start = UnixSeconds(MAX_SAFE_INTEGER - 300);
    let latest_end = UnixSeconds(MAX_SAFE_INTEGER);
    assert!(valid_window(latest_start, latest_end, MAX_SAFE_INTEGER - 1));
    assert!(!valid_window(latest_start, latest_end, MAX_SAFE_INTEGER));

    let mut free_reach = BTreeMap::<&'static str, u64>::new();
    let mut boundary_reach = BTreeMap::<&'static str, u64>::new();
    hegel::Hegel::new(|case: hegel::TestCase| {
        let lifetime = case.draw(gs::integers::<i64>().min_value(-60).max_value(360));
        let elapsed = case.draw(gs::integers::<i64>().min_value(-60).max_value(320));
        // Keep iat, exp and now in range without changing either drawn offset.
        let issued = case.draw(
            gs::integers::<i64>()
                .min_value(0.max(-lifetime).max(-elapsed))
                .max_value(MAX_SAFE_INTEGER - 0.max(lifetime).max(elapsed)),
        );
        let bin = check_window(issued, lifetime, elapsed);
        *free_reach.entry(bin).or_default() += 1;

        let boundary_issued = case.draw(
            gs::integers::<i64>()
                .min_value(6)
                .max_value(MAX_SAFE_INTEGER - 301),
        );
        let bounded = case.draw(gs::integers::<i64>().min_value(2).max_value(300));
        for (duration, age) in [
            (bounded, -5),
            (bounded, -6),
            (bounded, bounded - 1),
            (bounded, bounded),
            (300, 0),
            (301, 0),
            (0, 0),
        ] {
            let bin = check_window(boundary_issued, duration, age);
            *boundary_reach.entry(bin).or_default() += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(CASES))
    .run();
    eprintln!("MCP portal window Hegel free_reach (test_cases={CASES}) {free_reach:?}");
    eprintln!("MCP portal window Hegel boundary_reach (test_cases={CASES}) {boundary_reach:?}");
    for bin in ["nonpositive", "overlong", "future", "expired", "inside"] {
        assert!(free_reach.contains_key(bin), "free draws missed {bin}");
    }
    assert_eq!(boundary_reach.len(), 7);
    assert_eq!(free_reach.values().sum::<u64>(), CASES);
    assert!(boundary_reach.values().all(|&count| count == CASES));
}

#[derive(Deserialize)]
struct SignInGolden {
    issuer: String,
    organization_id: OrganizationId,
    workspace_id: WorkspaceId,
    person_id: PersonId,
    now_seconds: i64,
    expires_at: UnixSeconds,
    jwks: Value,
    portal_caller_token: String,
    connect_grant_token: String,
    sealed_capability_token: String,
}

#[tokio::test]
async fn mcp_portal_token_cross_repo_golden() {
    let golden: SignInGolden =
        serde_json::from_str(include_str!("../fixtures/mcp_portal_token_golden.json")).unwrap();
    let clock = Arc::new(TestClock(AtomicI64::new(golden.now_seconds)));
    let fetches = Arc::new(AtomicUsize::new(0));
    let source = TestKeys {
        fetches: fetches.clone(),
        clock: clock.clone(),
        receipt: Some(golden.now_seconds),
        jwks: golden.jwks,
    };
    let signatures = IssuerSignatureVerifier::new(
        TestCrypto,
        source,
        Arc::<IssuerKeyCache>::default(),
        clock.clone(),
    );
    let verifier = McpPortalTokenVerifier::new(signatures, clock, golden.issuer);
    let org = &golden.organization_id;
    let workspace = &golden.workspace_id;
    // Check refusals before the valid token can warm the issuer cache.
    assert!(golden.sealed_capability_token.starts_with("pcv2."));
    for token in [
        golden.connect_grant_token.as_str(),
        golden.sealed_capability_token.as_str(),
        "pcv1.c3ludGhldGlj",
    ] {
        assert_eq!(
            verifier.verify(token, org, workspace).await,
            Err(McpPortalTokenRefusal::Rejected)
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
    }
    let verified = verifier
        .verify(&golden.portal_caller_token, org, workspace)
        .await
        .unwrap();
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert_eq!(verified.workspace_id(), workspace);
    assert_eq!(verified.expires_at(), golden.expires_at);
    assert_eq!(
        verified.into_caller(),
        McpPortalCallerClaim::Person {
            person_id: golden.person_id
        }
    );
}
