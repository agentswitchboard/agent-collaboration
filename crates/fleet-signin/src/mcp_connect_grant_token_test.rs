use super::*;
use crate::{IssuerKeyCache, mcp_token_fixtures::*};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hegel::generators as gs;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

fn claims() -> Value {
    json!({"iss":ISSUER, "aud":"switchboard-mcp-connect", "token_profile":"mcp-connect-grant",
        "sub":ID, "sid":SPACE, "jti":OTHER, "organization_id":ORG, "iat":NOW, "exp":NOW+60})
}

async fn verify(
    token: &str,
    receipt: Option<i64>,
    expected_fetches: usize,
) -> Result<VerifiedMcpConnectGrant, McpConnectGrantRefusal> {
    let clock = Arc::new(TestClock(AtomicI64::new(NOW)));
    let fetches = Arc::new(AtomicUsize::new(0));
    let source = TestKeys {
        fetches: fetches.clone(),
        clock: clock.clone(),
        receipt,
        jwks: test_jwks(),
    };
    let signatures = IssuerSignatureVerifier::new(
        TestCrypto,
        source,
        Arc::<IssuerKeyCache>::default(),
        clock.clone(),
    );
    let verifier = McpConnectGrantVerifier::new(signatures, clock, ISSUER.into());
    let outcome = verifier
        .verify(
            token,
            &ORG.to_owned().try_into().unwrap(),
            &ID.parse().unwrap(),
        )
        .await;
    assert_eq!(fetches.load(Ordering::SeqCst), expected_fetches);
    outcome
}

#[tokio::test]
async fn signed_grant_preserves_scope_and_checks_expiry_after_key_io() {
    use McpConnectGrantRefusal::{Rejected, Unavailable};
    let token = sign(&header(), &claims());
    let proof = verify(&token, Some(NOW + 59), 1).await.unwrap();
    assert_eq!(proof.workspace_id(), None);
    assert_eq!(proof.jti(), OTHER);
    assert_eq!(proof.session_id(), SPACE);
    assert_eq!(proof.person_id().as_str(), ID);
    assert_eq!(proof.organization_id().as_str(), ORG);
    assert_eq!(proof.expires_at(), UnixSeconds(NOW + 60));
    assert_eq!(verify(&token, Some(NOW + 60), 1).await, Err(Rejected));
    assert_eq!(verify(&token, None, 1).await, Err(Unavailable));
    let (input, _) = token.rsplit_once('.').unwrap();
    let forged = format!("{input}.{}", URL_SAFE_NO_PAD.encode([0; 64]));
    assert_eq!(verify(&forged, Some(NOW), 1).await, Err(Rejected));
    let mut payload = claims();
    payload["workspace_id"] = json!(SPACE);
    let proof = verify(&sign(&header(), &payload), Some(NOW), 1)
        .await
        .unwrap();
    assert_eq!(proof.workspace_id().unwrap().as_str(), SPACE);
}

#[tokio::test]
async fn malformed_grant_never_fetches_keys() {
    use McpConnectGrantRefusal::Rejected;
    let token = sign(&header(), &claims());
    let (input, _) = token.rsplit_once('.').unwrap();
    for bad in [
        format!("pcv1.{token}"),
        format!("pcv2.{token}"),
        format!("{token}="),
        format!("{input}.{}", URL_SAFE_NO_PAD.encode([0; 63])),
        format!("{token}.extra"),
    ] {
        assert_eq!(verify(&bad, None, 0).await, Err(Rejected));
    }
    for (key, value) in [
        ("alg", "RS256"),
        ("kid", ""),
        ("typ", "JWT"),
        ("extra", "bad"),
        ("kid", &"a".repeat(16_384)),
    ] {
        let mut bad = header();
        bad[key] = json!(value);
        assert_eq!(
            verify(&sign(&bad, &claims()), None, 0).await,
            Err(Rejected),
            "{key}"
        );
    }
}

#[tokio::test]
async fn claims_bind_the_person_and_organization_before_key_io() {
    use McpConnectGrantRefusal::{Rejected, WrongOrganization, WrongPerson};
    for (key, value, reason) in [
        ("iss", json!("https://other.invalid"), Rejected),
        ("aud", json!("switchboard-mcp-portal"), Rejected),
        ("token_profile", json!("mcp-portal-caller"), Rejected),
        ("sub", json!(OTHER), WrongPerson),
        ("organization_id", json!(OTHER), WrongOrganization),
        ("organization_id", json!(ORG.to_uppercase()), Rejected),
        ("jti", json!(OTHER.to_uppercase()), Rejected),
        ("sid", json!(SPACE.replace("-7000-", "-4000-")), Rejected),
        ("workspace_id", Value::Null, Rejected),
        ("workspace_id", json!(SPACE.to_uppercase()), Rejected),
        ("exp", json!(NOW + 59), Rejected),
        ("exp", json!(NOW + 61), Rejected),
        ("extra", json!(true), Rejected),
    ] {
        let mut bad = claims();
        bad[key] = value;
        assert_eq!(
            verify(&sign(&header(), &bad), None, 0).await,
            Err(reason),
            "{key}"
        );
    }
}

#[test]
fn grant_window_is_exactly_sixty_seconds_with_bounded_skew() {
    use std::collections::BTreeMap;
    const CASES: u64 = 600;
    const MAX: i64 = 9_007_199_254_740_991;
    let check = |issued: i64, duration: i64, age: i64| {
        assert_eq!(
            valid_window(
                UnixSeconds(issued),
                UnixSeconds(issued + duration),
                issued + age
            ),
            duration == 60 && (-5..=59).contains(&age),
            "issued={issued} duration={duration} age={age}"
        );
        match (duration, age) {
            (..=59, _) => "short",
            (61.., _) => "long",
            (_, ..=-6) => "future",
            (_, -5) => "skew limit",
            (_, 59) => "last second",
            (_, 60..) => "expired",
            _ => "inside",
        }
    };
    check(0, 60, 0);
    check(MAX - 60, 60, 60);
    let mut free_reach = BTreeMap::<_, u64>::new();
    let mut age_reach = BTreeMap::<_, u64>::new();
    let mut boundary_reach = BTreeMap::<_, u64>::new();
    hegel::Hegel::new(|case: hegel::TestCase| {
        let duration = case.draw(gs::integers::<i64>().min_value(-60).max_value(360));
        let age = case.draw(gs::integers::<i64>().min_value(-30).max_value(90));
        let issued = case.draw(
            gs::integers::<i64>()
                .min_value(0.max(-duration).max(-age))
                .max_value(MAX - duration.max(age).max(60)),
        );
        *free_reach.entry(check(issued, duration, age)).or_default() += 1;
        *age_reach.entry(check(issued, 60, age)).or_default() += 1;
        let start = case.draw(gs::integers::<i64>().min_value(6).max_value(MAX - 61));
        for (duration, age) in [
            (59, 0),
            (61, 0),
            (60, -6),
            (60, -5),
            (60, 0),
            (60, 59),
            (60, 60),
        ] {
            *boundary_reach
                .entry(check(start, duration, age))
                .or_default() += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(CASES))
    .run();
    eprintln!(
        "MCP grant window Hegel free_reach {free_reach:?}, exact_duration_age {age_reach:?}, boundary_reach {boundary_reach:?}"
    );
    for bin in ["short", "long"] {
        assert!(free_reach.contains_key(bin), "free draws missed {bin}");
    }
    for bin in ["future", "expired", "inside"] {
        assert!(age_reach.contains_key(bin), "age draws missed {bin}");
    }
    assert_eq!(free_reach.values().sum::<u64>(), CASES);
    assert_eq!(age_reach.values().sum::<u64>(), CASES);
    assert_eq!(boundary_reach.len(), 7);
    assert!(boundary_reach.values().all(|&count| count == CASES));
}

#[derive(serde::Deserialize)]
struct SignInGolden {
    issuer: String,
    organization_id: OrganizationId,
    workspace_id: WorkspaceId,
    person_id: PersonId,
    now_seconds: i64,
    jwks: Value,
    portal_caller_token: String,
    connect_grant_token: String,
    sealed_capability_token: String,
}

/// Sign-in's own minted tokens: only the connect grant verifies as one, and
/// every other profile is refused before the issuer keys are fetched.
#[tokio::test]
async fn mcp_connect_grant_token_cross_repo_golden() {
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
    let verifier = McpConnectGrantVerifier::new(signatures, clock, golden.issuer);
    let org = &golden.organization_id;
    let person = &golden.person_id;
    // Check refusals before the valid grant can warm the issuer cache.
    assert!(golden.sealed_capability_token.starts_with("pcv2."));
    for token in [
        golden.portal_caller_token.as_str(),
        golden.sealed_capability_token.as_str(),
        "pcv1.c3ludGhldGlj",
    ] {
        assert_eq!(
            verifier.verify(token, org, person).await,
            Err(McpConnectGrantRefusal::Rejected)
        );
        assert_eq!(fetches.load(Ordering::SeqCst), 0);
    }
    let verified = verifier
        .verify(&golden.connect_grant_token, org, person)
        .await
        .unwrap();
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert_eq!(verified.person_id(), person);
    assert_eq!(verified.organization_id(), org);
    assert_eq!(verified.workspace_id(), Some(&golden.workspace_id));
    assert_eq!(verified.expires_at(), UnixSeconds(golden.now_seconds + 60));
}
