//! TLS peer for the person device grant and deliberately mismatched refresh replies.
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Form, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, Version, header},
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use central_person_link_client::test_support::fixture_authority::{
    ADMIN_AUDIENCE, CLIENT_ID, INITIAL_SECONDS, IssuerKey, decode_segment, fleet_claims,
    sha256_url, verify_dpop_key,
};
use collaboration_central_conformance::signin_fixtures::fresh_request_id;
use router_clock::{ManualClock, RuntimeClock};
use serde::Deserialize;
use serde_json::json;

use super::{PERSON, TestIssuer};

#[derive(Clone, Copy)]
pub(super) enum Reply {
    Error(&'static str),
    Outage,
    Approved,
    OtherOrganization,
    OtherKey,
    Lost,
    Oversized,
}

pub(super) struct DeviceIssuer {
    started: AtomicBool,
    origin: String,
    clock: Arc<ManualClock>,
    signing: IssuerKey,
    secret: String,
    pub(super) refresh: String,
    pub(super) proof_key: Mutex<Option<Vec<u8>>>,
    pub(super) polls: Mutex<Vec<i64>>,
    pub(super) withheld: tokio::sync::Notify,
    pub(super) release: tokio::sync::Notify,
    ids: Mutex<HashSet<uuid::Uuid>>,
    replies: Mutex<VecDeque<Reply>>,
}

impl DeviceIssuer {
    pub(super) fn start(issuer: &mut TestIssuer, replies: Vec<Reply>) -> Arc<Self> {
        Self::configured(issuer, replies, 600, false)
    }

    pub(super) fn configured(
        issuer: &mut TestIssuer,
        replies: Vec<Reply>,
        expires_in: u64,
        wrong_origin: bool,
    ) -> Arc<Self> {
        let device = Arc::new(Self {
            started: AtomicBool::new(false),
            origin: issuer.origin.clone(),
            clock: issuer.clock.clone(),
            signing: IssuerKey::generate(),
            secret: fresh_request_id(INITIAL_SECONDS).unwrap(),
            refresh: fresh_request_id(INITIAL_SECONDS).unwrap(),
            proof_key: Mutex::new(None),
            polls: Mutex::new(Vec::new()),
            withheld: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            ids: Mutex::new(HashSet::new()),
            replies: Mutex::new(replies.into()),
        });
        let origin = if wrong_origin {
            "https://other.example.invalid"
        } else {
            &issuer.origin
        };
        let body = json!({
            "device_code":device.secret,
            "user_code":"TEST-ONLY",
            "verification_uri":format!("{origin}/device"),
            "expires_in":expires_in,
            "interval":5
        });
        let keys: HashSet<_> = body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            HashSet::from([
                "device_code",
                "user_code",
                "verification_uri",
                "expires_in",
                "interval"
            ])
        );
        let start = move |State(issuer): State<Arc<Self>>,
                          version: Version,
                          headers: HeaderMap,
                          Form(form): Form<StartForm>| async move {
            assert_request(version, &headers);
            assert!(!headers.contains_key("dpop"));
            assert_eq!(
                headers.get(header::USER_AGENT).unwrap(),
                concat!("codex-router/", env!("CARGO_PKG_VERSION"))
            );
            assert_eq!(form.client_id, CLIENT_ID);
            assert_eq!(form.organization_id, PERSON.organization);
            assert_eq!(form.resource, ADMIN_AUDIENCE);
            assert_eq!(form.scope, "fleet:admin offline_access");
            assert!(!issuer.started.swap(true, Ordering::SeqCst));
            ([(header::CACHE_CONTROL, "no-store")], Json(body))
        };
        issuer.serve(
            Router::new()
                .route("/api/auth/device/code", post(start))
                .route("/api/auth/oauth2/token", post(exchange))
                .with_state(device.clone()),
        );
        device
    }

    fn verify_proof(&self, headers: &HeaderMap, now: i64) -> String {
        assert_eq!(headers.get_all("dpop").iter().count(), 1);
        let proof = headers.get("dpop").unwrap().to_str().unwrap();
        let header = decode_segment(proof.split('.').next().unwrap()).unwrap();
        let jwk = header.get("jwk").unwrap();
        let mut public = vec![4];
        for coordinate in ["x", "y"] {
            let bytes = URL_SAFE_NO_PAD
                .decode(jwk[coordinate].as_str().unwrap())
                .unwrap();
            assert_eq!(bytes.len(), 32);
            public.extend(bytes);
        }
        let jkt = sha256_url(&serde_json::to_vec(jwk).unwrap());
        let id = verify_dpop_key(
            proof,
            &public,
            &jkt,
            "POST",
            &format!("{}/api/auth/oauth2/token", self.origin),
            now,
            None,
        )
        .unwrap();
        assert!(self.ids.lock().unwrap().insert(id));
        assert_eq!(
            self.proof_key.lock().unwrap().get_or_insert(public.clone()),
            &public
        );
        jkt
    }
}

fn assert_request(version: Version, headers: &HeaderMap) {
    assert_eq!(version, Version::HTTP_11);
    assert_eq!(
        headers.get(header::CONTENT_TYPE).unwrap(),
        "application/x-www-form-urlencoded"
    );
    assert!(!headers.contains_key(header::AUTHORIZATION));
    assert!(!headers.contains_key(header::COOKIE));
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartForm {
    client_id: String,
    organization_id: String,
    resource: String,
    scope: String,
}

#[derive(Deserialize)]
#[serde(tag = "grant_type", deny_unknown_fields)]
enum TokenForm {
    #[serde(rename = "urn:ietf:params:oauth:grant-type:device_code")]
    Device {
        client_id: String,
        resource: String,
        device_code: String,
    },
    #[serde(rename = "refresh_token")]
    Refresh {
        client_id: String,
        resource: String,
        refresh_token: String,
    },
}

async fn exchange(
    State(issuer): State<Arc<DeviceIssuer>>,
    version: Version,
    headers: HeaderMap,
    Form(form): Form<TokenForm>,
) -> Response {
    assert_request(version, &headers);
    assert!(!headers.contains_key(header::USER_AGENT));
    let (client_id, resource) = match form {
        TokenForm::Device {
            client_id,
            resource,
            device_code,
        } => {
            assert!(issuer.started.load(Ordering::SeqCst));
            assert!(device_code == issuer.secret);
            (client_id, resource)
        }
        TokenForm::Refresh {
            client_id,
            resource,
            refresh_token,
        } => {
            assert!(!issuer.started.load(Ordering::SeqCst));
            assert!(!refresh_token.is_empty());
            (client_id, resource)
        }
    };
    assert_eq!(client_id, CLIENT_ID);
    assert_eq!(resource, ADMIN_AUDIENCE);
    let now = issuer.clock.utc_now().timestamp();
    let jkt = issuer.verify_proof(&headers, now);
    issuer.polls.lock().unwrap().push(now - INITIAL_SECONDS);
    let reply = issuer.replies.lock().unwrap().pop_front().unwrap();
    match reply {
        Reply::Error(word) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error":word}))).into_response()
        }
        Reply::Outage => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, "17")],
            "<html> ".repeat(10 * 1024),
        )
            .into_response(),
        Reply::Oversized => " ".repeat(65537).into_response(),
        Reply::Lost => {
            issuer.withheld.notify_one();
            issuer.release.notified().await;
            StatusCode::GONE.into_response()
        }
        Reply::Approved | Reply::OtherOrganization | Reply::OtherKey => {
            let mut claims = fleet_claims(PERSON, &issuer.origin, now, &jkt);
            match reply {
                Reply::OtherOrganization => claims.as_object_mut().unwrap().extend([(
                    "organization_id".to_owned(),
                    json!("019f0000-0000-7000-8000-00000000b207"),
                )]),
                Reply::OtherKey => claims
                    .as_object_mut()
                    .unwrap()
                    .extend([("cnf".to_owned(), json!({"jkt":"other-key"}))]),
                _ => {}
            }
            let token = issuer.signing.sign("at+jwt", &claims);
            Json(json!({"access_token":token,"token_type":"DPoP","refresh_token":issuer.refresh}))
                .into_response()
        }
    }
}
