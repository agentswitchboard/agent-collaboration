use super::NativeSignInTrust;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use collaboration_central_core::SignInTrustSettings;
use fleet_contracts::FleetOrganizationStatementRefusal;
use fleet_identity_protocol::OrganizationId;
use router_clock::ManualClock;
use runtime_primitives::SyncTime;
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000b2a1";
const OTHER_ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000b2b1";
const NOW_SECONDS: i64 = 1_900_000_000;

struct SignInTestClock(Arc<ManualClock>);

impl fleet_runtime_ports::Clock for SignInTestClock {
    fn now(&self) -> fleet_runtime_ports::SyncTime {
        let sample = runtime_primitives::Clock::now(self.0.as_ref());
        fleet_runtime_ports::SyncTime::from_unix_millis(sample.unix_millis())
    }
}

/// Sign-in trust for a key client under test; that client needs the process TLS
/// provider every entry installs first, so it is installed here.
fn settings(jwks_url: String) -> SignInTrustSettings {
    crate::test_support::install_tls_provider().unwrap();
    SignInTrustSettings {
        issuer: "https://sign-in.example.invalid".into(),
        audience: "https://central.example.invalid/identity".into(),
        admin_audience: "https://central.example.invalid/admin".into(),
        web_link_audience: "https://central.example.invalid/ws-web".into(),
        cli_link_audience: "https://central.example.invalid/ws-cli".into(),
        allowed_web_origin: "https://sign-in.example.invalid".into(),
        machine_audience: "https://central.example.invalid/machine".into(),
        public_origin: "https://central.example.invalid".into(),
        jwks_url,
        service_id: None,
    }
}

fn statement(organization: &str) -> TestResult<String> {
    let header = json!({"typ":"fleet-organization-stamp+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"});
    let claims = json!({
        "purpose":"fleet-organization-stamp","version":1,
        "iss":"https://sign-in.example.invalid",
        "aud":"https://central.example.invalid/identity",
        "sub":organization,"organization_id":organization,
        "iat":NOW_SECONDS - 60,"exp":NOW_SECONDS + 600
    });
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
    );
    // Fixed public test seed, never a deployment signing key.
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32])
        .map_err(|_| "fixture ML-DSA-65 key")?;
    let mut signature = vec![0; fleet_runtime_ports::ML_DSA_65_SIGNATURE_BYTES];
    signer
        .sign(signed.as_bytes(), &mut signature)
        .map_err(|_| "fixture signature")?;
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

struct PublishedKeys {
    url: String,
    retired: Arc<AtomicBool>,
    fetches: Arc<AtomicUsize>,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), std::io::Error>>,
}

impl PublishedKeys {
    async fn start() -> TestResult<Self> {
        let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32])
            .map_err(|_| "fixture ML-DSA-65 key")?;
        let public_key = URL_SAFE_NO_PAD.encode(signer.public_key().as_ref());
        let retired = Arc::new(AtomicBool::new(false));
        let fetches = Arc::new(AtomicUsize::new(0));
        let published_retired = retired.clone();
        let published_fetches = fetches.clone();
        let router = axum::Router::new().route(
            "/jwks",
            axum::routing::get(move || {
                let public_key = public_key.clone();
                let retired = published_retired.load(Ordering::SeqCst);
                let generation = published_fetches.fetch_add(1, Ordering::SeqCst)+1;
                async move {
                    let kid = if retired {"019f0000-0000-7000-8000-00000000aa08"} else {"019f0000-0000-7000-8000-00000000aa07"};
                    let keys = json!({"key_set_order":{"restore_epoch":0,"generation":generation},"keys":[{"kid":kid,"kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":public_key}]});
                    // A larger provider max-age must still obey core's 60s cap.
                    (
                        [("cache-control", "public, max-age=3600")],
                        axum::Json(keys),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/jwks", listener.local_addr()?);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        });
        Ok(Self {
            url,
            retired,
            fetches,
            stop,
            task,
        })
    }

    async fn shutdown(self) -> TestResult {
        let _ = self.stop.send(());
        self.task.await??;
        Ok(())
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions compare real fetched keys and injected-clock expiry while fixture errors propagate."
)]
#[tokio::test]
async fn native_factory_preserves_org_binding_refresh_bound_and_current_clock() -> TestResult {
    // Arrange: actual HTTP publication and AWS-LC verification, one injected clock.
    let keys = PublishedKeys::start().await?;
    let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(
        NOW_SECONDS * 1000,
    ))?);
    let trust = NativeSignInTrust::new(settings(keys.url.clone()))?;
    let organization = OrganizationId::try_from(ORGANIZATION.to_owned())?;
    let verifier = trust
        .for_organization(organization, Arc::new(SignInTestClock(clock.clone())))
        .map_err(|_| "fixture trust")?;
    let stamp = statement(ORGANIZATION)?;
    let other_stamp = statement(OTHER_ORGANIZATION)?;

    // Act: the cache is shared by separately constructed org verifiers.
    assert!(verifier.verify_statement(&stamp).await.is_ok());
    let foreign = verifier.verify_statement(&other_stamp).await;
    let other = trust
        .for_organization(
            OrganizationId::try_from(OTHER_ORGANIZATION.to_owned())?,
            Arc::new(SignInTestClock(clock.clone())),
        )
        .map_err(|_| "fixture other trust")?;
    assert!(other.verify_statement(&other_stamp).await.is_ok());
    let first_fetches = keys.fetches.load(Ordering::SeqCst);
    keys.retired.store(true, Ordering::SeqCst);
    clock.advance(Duration::from_millis(59_999))?;
    let inside_bound = verifier.verify_statement(&stamp).await;
    let inside_fetches = keys.fetches.load(Ordering::SeqCst);
    clock.advance(Duration::from_millis(1))?;
    let after_bound = verifier.verify_statement(&stamp).await;
    let boundary_fetches = keys.fetches.load(Ordering::SeqCst);

    // Assert: max-age cannot retain a retired key beyond core's cap.
    assert!(matches!(
        foreign,
        Err(FleetOrganizationStatementRefusal::OrganizationMismatch)
    ));
    assert!(inside_bound.is_ok());
    assert!(matches!(
        after_bound,
        Err(FleetOrganizationStatementRefusal::BadSignature)
    ));
    assert_eq!((first_fetches, inside_fetches, boundary_fetches), (1, 1, 2));

    // Restore publication; past the 30 second forced-refresh cooldown (C1) the
    // unknown kid refreshes. Then cross statement expiry using that same clock.
    keys.retired.store(false, Ordering::SeqCst);
    clock.advance(Duration::from_secs(30))?;
    assert!(verifier.verify_statement(&stamp).await.is_ok());
    clock.advance(Duration::from_secs(510))?;
    assert!(matches!(
        verifier.verify_statement(&stamp).await,
        Err(FleetOrganizationStatementRefusal::Expired)
    ));
    keys.shutdown().await?;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "The constructor must refuse invalid issuer configuration before key fetching."
)]
#[tokio::test]
async fn native_factory_refuses_invalid_trust_configuration() -> TestResult {
    let invalid_settings: [fn(&mut SignInTrustSettings); 4] = [
        |settings| settings.issuer.clear(),
        // H2: the five audiences are pairwise distinct.
        |settings| settings.cli_link_audience = settings.web_link_audience.clone(),
        |settings| settings.web_link_audience = settings.admin_audience.clone(),
        // C3: the allowed web origin is canonical and never falls back.
        |settings| settings.allowed_web_origin = "https://sign-in.example.invalid/".into(),
    ];
    for change in invalid_settings {
        let mut invalid = settings("http://127.0.0.1:1/jwks".into());
        change(&mut invalid);
        let trust = NativeSignInTrust::new(invalid)?;
        let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(
            NOW_SECONDS * 1000,
        ))?);
        let verifier = trust.for_organization(
            OrganizationId::try_from(ORGANIZATION.to_owned())?,
            Arc::new(SignInTestClock(clock)),
        );
        assert!(matches!(
            verifier,
            Err(fleet_signin::organization_authority::InvalidStampTrust)
        ));
    }
    Ok(())
}

#[tokio::test]
async fn loopback_http_fetch_verifies_a_statement_signed_by_the_third_akp_key() {
    use collaboration_central_conformance::signin_fixtures as signed;

    let keys = signed::SignInKeys::start().await.unwrap();
    let mut document = signed::published_keys().unwrap();
    let third_id = "019f0000-0000-7000-8000-00000000aa09";
    let third = signed::signing_key(9).unwrap();
    let published = document["keys"].as_array_mut().unwrap();
    published.push(json!({
        "kid":third_id, "kty":"AKP", "alg":"ML-DSA-65", "use":"sig",
        "pub":URL_SAFE_NO_PAD.encode(third.public_key().as_ref())
    }));
    assert_eq!(published.len(), 3);
    let size = serde_json::to_vec(&document).unwrap().len();
    assert!((8_000..8_500).contains(&size));
    assert!(size < super::MAX_JWKS_BODY_BYTES);
    keys.hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Document(document))
        .unwrap();
    let mut header = signed::stamp_header();
    header["kid"] = json!(third_id);
    let compact = signed::sign(&header, &signed::claims(ORGANIZATION, NOW_SECONDS), 9).unwrap();
    let trust = NativeSignInTrust::new(settings(keys.url.clone())).unwrap();
    let clock = ManualClock::starting_at(SyncTime::from_unix_millis(NOW_SECONDS * 1000)).unwrap();
    let verifier = trust
        .for_organization(
            OrganizationId::try_from(ORGANIZATION.to_owned()).unwrap(),
            Arc::new(SignInTestClock(Arc::new(clock))),
        )
        .unwrap();

    let verified = verifier.verify_statement(&compact).await.unwrap();
    assert_eq!(verified.digest().as_str(), signed::digest(&compact));
    let facts = verifier
        .verify_stored_statement_facts(&compact)
        .await
        .unwrap();
    let metadata = fleet_contracts::OrganizationStatementDigestReply::from(facts);
    assert_eq!(metadata.signing_key_id.as_str(), third_id);
    assert_eq!(keys.fetches(), 1);
    keys.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_issuer_keys_make_a_valid_person_link_unavailable() {
    use collaboration_central_conformance::signin_fixtures as signed;
    use collaboration_central_core::central_link_gate::CentralLinkRoute;

    let keys = signed::SignInKeys::start().await.unwrap();
    keys.hold_next_fetch()
        .send_issuer_reply(signed::IssuerReply::Document(json!({
            "keys": [], "key_set_order":{"restore_epoch":0,"generation":1}
        })))
        .unwrap();
    let mut configured = settings(keys.url.clone());
    configured.web_link_audience = signed::WEB_LINK_AUDIENCE.to_owned();
    let trust = NativeSignInTrust::new(configured).unwrap();
    let clock = ManualClock::starting_at(SyncTime::from_unix_millis(NOW_SECONDS * 1000)).unwrap();
    let organization = OrganizationId::try_from(ORGANIZATION.to_owned()).unwrap();
    let verifier = trust
        .for_link_upgrade(
            organization.clone(),
            Arc::new(SignInTestClock(Arc::new(clock))),
        )
        .unwrap();
    let person = signed::Person::owner(ORGANIZATION, NOW_SECONDS).unwrap();
    let token = signed::person_link::person_link_bearer(&person, NOW_SECONDS, 100, 140).unwrap();

    assert_eq!(
        verifier
            .verify_public_link(CentralLinkRoute::Web, &token, &organization)
            .await,
        Err(axum::http::StatusCode::SERVICE_UNAVAILABLE)
    );
    assert_eq!(keys.fetches(), 1);
    keys.shutdown().await.unwrap();
}

/// L1: the key fetch follows no redirect and reads at most 64 KiB.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assertions compare the real key routes' hits while fixture errors propagate."
)]
#[tokio::test]
async fn native_keys_refuse_a_redirect_and_an_oversized_document() -> TestResult {
    let keys = PublishedKeys::start().await?;
    let published = keys.url.clone();
    let signer = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[7; 32])
        .map_err(|_| "fixture ML-DSA-65 key")?;
    let public_key = URL_SAFE_NO_PAD.encode(signer.public_key().as_ref());
    let router = axum::Router::new()
        .route(
            "/moved",
            axum::routing::get(move || {
                let published = published.clone();
                async move { axum::response::Redirect::temporary(&published) }
            }),
        )
        .route(
            "/large",
            axum::routing::get(move || {
                // A valid key document, padded past the cap with JSON whitespace.
                let mut document = serde_json::to_vec(&json!({"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{"kid":"019f0000-0000-7000-8000-00000000aa07",
                    "kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":public_key}]}))
                .unwrap_or_default();
                document.resize(64 * 1024 + 1, b' ');
                async move { document }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, router).await });
    for path in ["/moved", "/large"] {
        let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(
            NOW_SECONDS * 1000,
        ))?);
        let trust = NativeSignInTrust::new(settings(format!("{origin}{path}")))?;
        let verifier = trust
            .for_organization(
                OrganizationId::try_from(ORGANIZATION.to_owned())?,
                Arc::new(SignInTestClock(clock)),
            )
            .map_err(|_| "fixture trust")?;
        assert!(
            verifier
                .verify_statement(&statement(ORGANIZATION)?)
                .await
                .is_err(),
            "{path}"
        );
    }
    assert_eq!(keys.fetches.load(Ordering::SeqCst), 0);
    server.abort();
    keys.shutdown().await?;
    Ok(())
}

/// H2/C3 boot check: a host with colliding audiences or a non-canonical web
/// origin never opens, so it can serve no link.
#[expect(
    clippy::panic_in_result_fn,
    reason = "Each invalid deployment must be refused before the host opens."
)]
#[tokio::test]
async fn a_host_with_invalid_link_trust_never_opens() -> TestResult {
    let changes: [fn(&mut SignInTrustSettings); 9] = [
        |settings| settings.cli_link_audience = settings.machine_audience.clone(),
        |settings| settings.web_link_audience = settings.audience.clone(),
        |settings| settings.allowed_web_origin = "null".into(),
        |settings| settings.allowed_web_origin = "https://*.example.invalid".into(),
        |settings| settings.allowed_web_origin = "https://app.example.invalid/foo".into(),
        |settings| settings.allowed_web_origin = "https://app.example.invalid,".into(),
        |settings| {
            settings.allowed_web_origin =
                "https://auth.example.invalid, https://app.example.invalid".into()
        },
        |settings| {
            settings.allowed_web_origin =
                "https://app.example.invalid,https://app.example.invalid".into()
        },
        |settings| {
            settings.allowed_web_origin =
                "https://a.test,https://b.test,https://c.test,https://d.test,https://e.test".into()
        },
    ];
    for change in changes {
        let root = tempfile::tempdir()?;
        let mut invalid = settings("http://127.0.0.1:1/jwks".into());
        change(&mut invalid);
        let clock = Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(
            NOW_SECONDS * 1000,
        ))?);
        assert!(
            crate::TokioWorkspaceHost::open_with_signin(root.path(), clock, invalid)
                .await
                .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_host_accepts_one_through_four_canonical_web_origins() {
    let origins = [
        "https://auth.example.invalid",
        "https://app.example.invalid",
        "https://third.example.invalid",
        "https://fourth.example.invalid",
    ];
    for count in 1..=4 {
        let root = tempfile::tempdir().unwrap();
        let mut configured = settings("http://127.0.0.1:1/jwks".into());
        configured.allowed_web_origin = origins[..count].join(",");
        let expected = configured.allowed_web_origin.clone();
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));

        let host = crate::TokioWorkspaceHost::open_with_signin(root.path(), clock, configured)
            .await
            .unwrap();

        assert_eq!(host.allowed_web_origin(), Some(expected.as_str()));
        host.close().await;
    }
}

#[tokio::test]
async fn a_listed_app_origin_never_becomes_a_trusted_jwt_issuer() {
    use collaboration_central_conformance::signin_fixtures as signed;
    use collaboration_central_core::central_link_gate::CentralLinkRoute;

    // Arrange: real JWKS and signatures with the same key for both issuers.
    let keys = PublishedKeys::start().await.unwrap();
    let mut configured = settings(keys.url.clone());
    configured.web_link_audience = signed::WEB_LINK_AUDIENCE.to_owned();
    let app_origin = "https://app.example.invalid";
    configured.allowed_web_origin = format!("{},{app_origin}", configured.issuer);
    let trust = NativeSignInTrust::new(configured).unwrap();
    let clock =
        Arc::new(ManualClock::starting_at(SyncTime::from_unix_millis(NOW_SECONDS * 1000)).unwrap());
    let organization = OrganizationId::try_from(ORGANIZATION.to_owned()).unwrap();
    let verifier = trust
        .for_link_upgrade(organization.clone(), Arc::new(SignInTestClock(clock)))
        .unwrap();
    let person = signed::Person::owner(ORGANIZATION, NOW_SECONDS).unwrap();
    let token = signed::person_link::person_link_bearer(&person, NOW_SECONDS, 100, 140).unwrap();
    let mut claims: serde_json::Value = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(token.split('.').nth(1).unwrap())
            .unwrap(),
    )
    .unwrap();
    claims["iss"] = json!(app_origin);
    let wrong_issuer = signed::sign(
        &json!({"typ":"at+jwt","alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"}),
        &claims,
        7,
    )
    .unwrap();

    // Act / Assert: admitting app's Origin does not admit app-issued tokens.
    assert!(
        verifier
            .verify_public_link(CentralLinkRoute::Web, &token, &organization)
            .await
            .is_ok()
    );
    assert_eq!(
        verifier
            .verify_public_link(CentralLinkRoute::Web, &wrong_issuer, &organization)
            .await,
        Err(axum::http::StatusCode::UNAUTHORIZED),
    );
    assert_eq!(keys.fetches.load(Ordering::SeqCst), 1);
    keys.shutdown().await.unwrap();
}

#[tokio::test]
async fn native_person_access_token_and_request_proof_use_their_distinct_algorithms() {
    use collaboration_central_conformance::signin_fixtures as signed;
    use fleet_signin::person_proof::{
        PersonProofVerifier, PersonRequestPolicy, PersonRequestRefusal,
    };
    let keys = PublishedKeys::start().await.unwrap();
    let trust = NativeSignInTrust::new(settings(keys.url.clone())).unwrap();
    let clock = Arc::new(SignInTestClock(Arc::new(
        ManualClock::starting_at(SyncTime::from_unix_millis(NOW_SECONDS * 1000)).unwrap(),
    )));
    let source = super::NativeSignInKeys {
        client: trust.client,
        source: keys.url.clone(),
    };
    let signatures = super::IssuerSignatureVerifier::new(
        super::NativeMlDsa65,
        source,
        trust.cache,
        clock.clone(),
    );
    let verifier = PersonProofVerifier::new(
        signatures,
        super::NativeEs256,
        clock,
        PersonRequestPolicy {
            issuer: signed::ISSUER.into(),
            audience: signed::ADMIN_AUDIENCE.into(),
            public_origin: signed::PUBLIC_ORIGIN.into(),
        },
    );
    let person = signed::Person::owner(ORGANIZATION, NOW_SECONDS).unwrap();
    let jti = signed::fresh_request_id(NOW_SECONDS).unwrap();
    let headers = person
        .headers("/admin", &json!({}), &jti, NOW_SECONDS)
        .unwrap();
    let [("authorization", authorization), ("dpop", proof)] = headers.as_slice() else {
        panic!("missing fixture headers")
    };
    let checked = verifier
        .verify("/admin", "POST", authorization, proof)
        .await
        .unwrap();
    assert_eq!(checked.facts().person_id, signed::OWNER);
    assert_eq!(checked.facts().request_id.to_string(), jti);
    let changed = signed::tamper_signature(proof).unwrap();
    assert_eq!(
        verifier
            .verify("/admin", "POST", authorization, &changed)
            .await
            .unwrap_err(),
        PersonRequestRefusal::ProofSignature
    );
    assert_eq!(keys.fetches.load(Ordering::SeqCst), 1);
    keys.shutdown().await.unwrap();
}
