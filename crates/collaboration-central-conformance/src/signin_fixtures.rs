//! Real sign-in signatures and loopback key publication for both host suites.
//! Every business time is supplied by the scenario's injected clock.
use crate::ConformanceResult;
use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
#[cfg(feature = "session-link-test-support")]
mod approval_case_registration;
#[cfg(feature = "session-link-test-support")]
mod approval_harness;
mod removed_private_routes;
pub use removed_private_routes::check_removed_private_routes;
#[cfg(feature = "session-link-test-support")]
pub use removed_private_routes::check_websocket_route_absent;
#[cfg(feature = "session-link-test-support")]
pub mod approval_routes;
#[cfg(feature = "session-link-test-support")]
mod approval_rows;
#[cfg(feature = "session-link-test-support")]
pub mod approval_socket;
mod issuer_replies;
use issuer_replies::IssuerReplies;
pub use issuer_replies::{HeldIssuerFetch, IssuerReply};
mod machine_tokens;
pub use machine_tokens::{
    MACHINE_AUDIENCE, enroll_another_machine, machine_token, resign_machine_token,
};
mod one_id_vectors;
#[cfg(feature = "session-link-test-support")]
pub mod person_approval_races;
mod person_requests;
pub use one_id_vectors::check_machine_identity_vectors;
#[cfg(feature = "session-link-test-support")]
pub use person_link::RevocationJourney;
pub use person_requests::{
    MEMBER, MEMBER_SUBJECT, ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, ProofKey, SESSION,
    canonical, fresh_request_id, sha256_url,
};

pub const ISSUER: &str = "https://sign-in.example.invalid";
pub const AUDIENCE: &str = "https://central.example.invalid/identity";
pub const ADMIN_AUDIENCE: &str = "https://central.example.invalid/admin";
pub const PUBLIC_ORIGIN: &str = "https://central.example.invalid";
/// Audience of the person bearer for central's `/ws/web` route.
pub const WEB_LINK_AUDIENCE: &str = "https://sign-in.example.invalid/audiences/central-ws-web";
/// Audience of the person bearer for central's `/ws/cli` route.
pub const CLI_LINK_AUDIENCE: &str = "https://sign-in.example.invalid/audiences/central-ws-cli";
/// The Sign-in web app's origin: the one `Origin` central's `/ws/web` admits.
pub const ALLOWED_WEB_ORIGIN: &str = ISSUER;
/// The historical B2 assertion time; scenarios may supply another sample.
pub const NOW_SECONDS: i64 = 1_900_000_000;
/// 120 days, the owner's statement lifetime.
pub const LIFETIME_SECONDS: i64 = 10_368_000;
/// The ruled machine login deadline, independent of the production policy constant.
pub const MACHINE_IDLE_LIMIT_SECONDS: i64 = 60 * 24 * 60 * 60;

pub fn signing_key(seed: u8) -> ConformanceResult<PqdsaKeyPair> {
    // Public test fixture only: never a deployment signing key.
    PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[seed; 32]).map_err(|_| "fixture seed".into())
}

pub const FIRST_ISSUER_KEY: &str = "019f0000-0000-7000-8000-00000000aa07";
const SECOND_ISSUER_KEY: &str = "019f0000-0000-7000-8000-00000000aa08";

/// Seed 9 signs with an unpublished key.
pub fn published_keys() -> ConformanceResult<Value> {
    published_keys_except(&[])
}

/// The published set without the keys the fixture has retired.
pub fn published_keys_except(retired: &[String]) -> ConformanceResult<Value> {
    published_at_generation(retired, 1 + u64::try_from(retired.len())?)
}

fn published_at_generation(retired: &[String], generation: u64) -> ConformanceResult<Value> {
    let mut keys = Vec::new();
    for (kid, seed) in [(FIRST_ISSUER_KEY, 7), (SECOND_ISSUER_KEY, 8)] {
        if !retired.iter().any(|gone| gone == kid) {
            let public = URL_SAFE_NO_PAD.encode(signing_key(seed)?.public_key().as_ref());
            keys.push(json!({"kid":kid,"kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":public}));
        }
    }
    Ok(json!({"key_set_order":{"restore_epoch":0,"generation":generation},"keys":keys}))
}

pub fn claims(organization: &str, now_seconds: i64) -> Value {
    json!({
        "purpose":"fleet-organization-stamp","version":1,"iss":ISSUER,"aud":AUDIENCE,
        "sub":organization,"organization_id":organization,
        "iat":now_seconds - 60,"exp":now_seconds - 60 + LIFETIME_SECONDS
    })
}

pub fn sign(header: &Value, claims: &Value, seed: u8) -> ConformanceResult<String> {
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(header)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims)?)
    );
    let mut signature = vec![0; 3309];
    signing_key(seed)?
        .sign(signed.as_bytes(), &mut signature)
        .map_err(|_| "fixture signing")?;
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

pub fn stamp_header() -> Value {
    json!({"typ":"fleet-organization-stamp+jwt","alg":"ML-DSA-65","kid":FIRST_ISSUER_KEY})
}

pub fn stamp(organization: &str, now_seconds: i64) -> ConformanceResult<String> {
    sign(&stamp_header(), &claims(organization, now_seconds), 7)
}

/// A valid statement signed by the published second key (seed 8).
pub fn stamp_under_second_key(organization: &str, now_seconds: i64) -> ConformanceResult<String> {
    stamp_under_second_key_at(organization, now_seconds, 0)
}

/// A valid setup statement under second, issued `issued_offset` seconds
/// after the fixture stamp: different bytes for each offset.
pub fn stamp_under_second_key_at(
    organization: &str,
    now_seconds: i64,
    issued_offset: i64,
) -> ConformanceResult<String> {
    let mut claims = claims(organization, now_seconds);
    set_claim(&mut claims, "iat", json!(now_seconds - 60 + issued_offset))?;
    sign(
        &json!({"typ":"fleet-organization-stamp+jwt","alg":"ML-DSA-65","kid":SECOND_ISSUER_KEY}),
        &claims,
        8,
    )
}

/// Flip one base64url symbol inside the signature, keeping the JWS decodable.
pub fn tamper_signature(statement: &str) -> ConformanceResult<String> {
    let mut bytes = statement.as_bytes().to_vec();
    let index = bytes.len().checked_sub(10).ok_or("statement too short")?;
    let symbol = bytes.get_mut(index).ok_or("statement too short")?;
    *symbol = if *symbol == b'A' { b'B' } else { b'A' };
    Ok(String::from_utf8(bytes)?)
}

pub fn digest(statement: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(statement.as_bytes()))
}

/// Another valid first statement for `organization`, issued `issued_offset`
/// seconds after `stamp`'s: different bytes, no predecessor.
pub fn first_statement(
    organization: &str,
    now_seconds: i64,
    issued_offset: i64,
) -> ConformanceResult<String> {
    let mut claims = claims(organization, now_seconds);
    set_claim(&mut claims, "iat", json!(now_seconds - 60 + issued_offset))?;
    set_claim(
        &mut claims,
        "exp",
        json!(now_seconds - 60 + issued_offset + LIFETIME_SECONDS),
    )?;
    sign(&stamp_header(), &claims, 7)
}

/// A renewal names its predecessor's digest inside its signed claims.
pub fn renewal(
    organization: &str,
    predecessor: &str,
    now_seconds: i64,
    issued_offset: i64,
) -> ConformanceResult<String> {
    let mut claims = claims(organization, now_seconds);
    set_claim(&mut claims, "iat", json!(now_seconds - 60 + issued_offset))?;
    set_claim(
        &mut claims,
        "exp",
        json!(now_seconds - 60 + issued_offset + LIFETIME_SECONDS),
    )?;
    set_claim(&mut claims, "replaces", json!(digest(predecessor)))?;
    sign(&stamp_header(), &claims, 7)
}

pub fn set_claim(claims: &mut Value, name: &str, value: Value) -> ConformanceResult<()> {
    claims
        .as_object_mut()
        .ok_or("claims are not an object")?
        .insert(name.to_owned(), value);
    Ok(())
}

/// The fixture sign-in service: only its published key set, over loopback.
pub struct SignInKeys {
    pub url: String,
    retired: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    fetches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    failing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    replies: std::sync::Arc<IssuerReplies>,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), std::io::Error>>,
}
impl SignInKeys {
    pub async fn start() -> ConformanceResult<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/api/auth/jwks", listener.local_addr()?);
        let retired = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let published = retired.clone();
        let fetches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = fetches.clone();
        let failing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let unavailable = failing.clone();
        let replies = std::sync::Arc::new(IssuerReplies::default());
        let scheduled = replies.clone();
        let router = axum::Router::new().route(
            "/api/auth/jwks",
            axum::routing::get(move || {
                let published = published.clone();
                let scheduled = scheduled.clone();
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let unavailable = unavailable.load(std::sync::atomic::Ordering::SeqCst);
                async move {
                    use axum::response::IntoResponse;
                    if let Some(response) = scheduled.next_response().await {
                        return response;
                    }
                    if unavailable {
                        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    let unavailable =
                        || axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
                    let Ok(retired) = published.lock() else {
                        return unavailable();
                    };
                    published_keys_except(&retired)
                        .map_or_else(|_| unavailable(), |keys| axum::Json(keys).into_response())
                }
            }),
        );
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
            failing,
            replies,
            stop,
            task,
        })
    }
    /// Stop publishing `kid`, as the sign-in service does once every central
    /// holds a statement under its successor and has restarted cold.
    pub fn retire(&self, kid: &str) -> ConformanceResult<()> {
        self.retired
            .lock()
            .map_err(|_| "retired key list poisoned")?
            .push(kid.to_owned());
        Ok(())
    }
    /// Every later key-set fetch answers 503, as an unreachable sign-in service:
    /// a token whose key is not cached cannot be verified (CentralUnavailable).
    pub fn fail_fetches(&self) {
        self.failing
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn hold_next_fetch(&self) -> HeldIssuerFetch {
        self.replies.hold_next()
    }

    /// How many times central has fetched the published key set.
    pub fn fetches(&self) -> usize {
        self.fetches.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub async fn shutdown(self) -> ConformanceResult<()> {
        let _ = self.stop.send(());
        self.task.await??;
        Ok(())
    }
}

mod statement_refusals;
pub use statement_refusals::{
    StatementRefusalCase, statement_refusal_case, statement_with_header, statement_with_times,
};

mod stamp_trace;
pub use stamp_trace::StampTrace;

mod issuer_order;
pub use issuer_order::{IssuerOrder, IssuerOrderHost, prove_issuer_completion_order};

mod issuer_trace;
mod standing_trace;
mod trust_trace;
pub use issuer_trace::{
    IssuerProbe, IssuerProbeKey, IssuerTracePlan, ScriptedKeyReply, prove_issuer_trace,
};
pub use standing_trace::{StandingProbe, StandingSample, prove_standing_trace};
pub use trust_trace::TrustTraceHost;

pub mod machine_lifecycle;

#[cfg(feature = "session-link-test-support")]
pub mod person_link;
