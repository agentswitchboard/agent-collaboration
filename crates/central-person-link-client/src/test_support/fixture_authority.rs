use crate::{
    ExpectedCredential, FleetCredentialError, FleetCredentialStore, LoadedCredential, clock_uuid,
};
use aws_lc_rs::{
    digest::{SHA256, SHA512, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{KeyPair, ML_DSA_65, ML_DSA_65_SIGNING, PqdsaKeyPair, UnparsedPublicKey},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use zeroize::Zeroizing;

pub const INITIAL_SECONDS: i64 = 1_900_000_000;
pub const CLIENT_ID: &str = "fixture-owner-fleet";
pub const ADMIN_AUDIENCE: &str = "https://central.example.invalid/admin";
pub const AUDIENCE: &str = "https://central.example.invalid/identity";
pub const PUBLIC_ORIGIN: &str = "https://central.example.invalid";

#[derive(Clone, Copy)]
pub struct FixturePerson {
    pub organization: &'static str,
    pub person: &'static str,
    pub subject: &'static str,
    pub policy: &'static str,
    pub session: &'static str,
}

pub(super) fn fresh_request_id(now: i64) -> String {
    clock_uuid(now.saturating_sub(1).saturating_mul(1_000)).to_string()
}

/// An in-memory login item. Clients sharing one `Arc` share its refresh lock
/// file, so their refreshes contend on a real `flock`.
pub struct FixtureCredential {
    stored: Mutex<Option<LoadedCredential>>,
    pub refuse_successor: AtomicBool,
    pub public_key: Vec<u8>,
    pub jkt: String,
    lock_directory: PathBuf,
    refresh_lock: PathBuf,
}

/// The access token the fixture item starts with; expired, so the first use refreshes.
pub const EXPIRED_INITIAL_ACCESS: &str = "fixture.expired-initial.access";

fn labeled_credential(bytes: Zeroizing<Vec<u8>>) -> LoadedCredential {
    let label = format!("fixture-label:{}", B64.encode(digest(&SHA512, &bytes)));
    LoadedCredential {
        bytes,
        observed_label: Some(label),
    }
}

impl FixtureCredential {
    pub fn new() -> Arc<Self> {
        let mut seed = Zeroizing::new([0u8; 32]);
        SystemRandom::new().fill(seed.as_mut()).unwrap();
        let key = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, seed.as_slice()).unwrap();
        let public = key.public_key().as_ref();
        assert_eq!(public.len(), 1_952);
        let jkt = akp_thumbprint(&B64.encode(public));
        let stored = json!({
            "state":"ready",
            "ml_dsa_65_seed":B64.encode(seed.as_slice()),
            "refresh_token":fresh_request_id(INITIAL_SECONDS),
            "access":{"token":EXPIRED_INITIAL_ACCESS, "expires_at_seconds":INITIAL_SECONDS},
        });
        Self::holding(
            Some(Zeroizing::new(serde_json::to_vec(&stored).unwrap())),
            public.to_vec(),
            jkt,
        )
    }

    pub fn empty() -> Arc<Self> {
        Self::holding(None, Vec::new(), String::new())
    }

    fn holding(stored: Option<Zeroizing<Vec<u8>>>, public_key: Vec<u8>, jkt: String) -> Arc<Self> {
        // A UUIDv7 stamped at the fixture's fixed instant, never the system clock;
        // its random bits keep concurrent fixtures apart.
        let lock_directory = std::env::temp_dir().join(format!(
            "central-login-fixture-{}",
            fresh_request_id(INITIAL_SECONDS)
        ));
        Arc::new(Self {
            stored: Mutex::new(stored.map(labeled_credential)),
            refuse_successor: AtomicBool::new(false),
            public_key,
            jkt,
            refresh_lock: lock_directory.join("central-login.lock"),
            lock_directory,
        })
    }

    pub fn refresh_matches(&self, expected: &str) -> bool {
        self.document().get("refresh_token").and_then(Value::as_str) == Some(expected)
    }

    pub fn initial_refresh(&self) -> String {
        self.document()
            .get("refresh_token")
            .and_then(Value::as_str)
            .unwrap()
            .to_owned()
    }

    pub fn document(&self) -> Value {
        let item = self.load().unwrap().unwrap();
        serde_json::from_slice(&item.bytes).unwrap()
    }
}

impl FleetCredentialStore for FixtureCredential {
    fn load(&self) -> Result<Option<LoadedCredential>, FleetCredentialError> {
        let stored = self.stored.lock().map_err(|_| FleetCredentialError::Read)?;
        Ok(stored.clone())
    }

    fn compare_and_save(
        &self,
        expected: ExpectedCredential<'_>,
        replacement: &[u8],
    ) -> Result<LoadedCredential, FleetCredentialError> {
        let mut saved = self.stored.lock().map_err(|_| FleetCredentialError::Save)?;
        let matches_saved = |loaded: &LoadedCredential| {
            saved.as_ref().is_some_and(|current| {
                current.bytes.as_slice() == loaded.bytes.as_slice()
                    && current.observed_label == loaded.observed_label
            })
        };
        let matches = match expected {
            ExpectedCredential::Absent => saved.is_none(),
            ExpectedCredential::Observed(loaded) => {
                loaded.observed_label.is_some() && matches_saved(loaded)
            }
            ExpectedCredential::ReplaceExisting(loaded) => matches_saved(loaded),
        };
        if !matches {
            return Err(FleetCredentialError::Changed);
        }
        let incoming: Value =
            serde_json::from_slice(replacement).map_err(|_| FleetCredentialError::Save)?;
        if incoming.get("state").and_then(Value::as_str) == Some("ready")
            && self.refuse_successor.load(Ordering::SeqCst)
        {
            return Err(FleetCredentialError::Save);
        }
        let written = labeled_credential(Zeroizing::new(replacement.to_vec()));
        *saved = Some(written.clone());
        Ok(written)
    }

    fn refresh_lock_path(&self) -> &Path {
        &self.refresh_lock
    }
}

impl Drop for FixtureCredential {
    fn drop(&mut self) {
        // Only this instance's own directory; absent when no refresh took the lock.
        let _ = std::fs::remove_dir_all(&self.lock_directory);
    }
}

pub struct IssuerKey(PqdsaKeyPair);

impl IssuerKey {
    pub fn generate() -> Self {
        Self(PqdsaKeyPair::generate(&ML_DSA_65_SIGNING).unwrap())
    }

    pub fn jwks(&self) -> Value {
        json!({"key_set_order":{"restore_epoch":0,"generation":1},"keys":[{"kid":"019f0000-0000-7000-8000-00000000aa07","kty":"AKP","alg":"ML-DSA-65","use":"sig","pub":B64.encode(self.0.public_key().as_ref())}]})
    }

    pub fn sign(&self, typ: &str, claims: &Value) -> String {
        let header =
            json!({"typ":typ,"alg":"ML-DSA-65","kid":"019f0000-0000-7000-8000-00000000aa07"});
        let input = format!("{}.{}", segment(&header), segment(claims));
        let mut signature = vec![0; 3309];
        self.0.sign(input.as_bytes(), &mut signature).unwrap();
        format!("{input}.{}", B64.encode(signature))
    }

    pub fn read_access_token(&self, token: &str) -> Option<Value> {
        let (input, signature) = token.rsplit_once('.')?;
        UnparsedPublicKey::new(&ML_DSA_65, self.0.public_key().as_ref())
            .verify(input.as_bytes(), &B64.decode(signature).ok()?)
            .ok()?;
        let (_, claims) = input.split_once('.')?;
        decode_segment(claims)
    }
}

pub(super) fn authority_claims(
    person: FixturePerson,
    issuer: &str,
    audience: &str,
    now: i64,
) -> Value {
    json!({
        "iss":issuer, "aud":audience, "sub":person.person, "iat":now, "exp":now+60,
        "jti":fresh_request_id(now),
        "organization_id":person.organization, "authorization_subject_id":person.subject,
        "person_revision":4, "organization_revision":3, "permission_policy_digest":person.policy,
        "permissions":["organization:view", "workspace:create"],
        "session_expires_at_ms":(INITIAL_SECONDS+3_600)*1000,
        "authorization_snapshot_at_ms":now*1000,
        "authorization_snapshot_valid_until_ms":(now+300)*1000,
        "second_factor_at":INITIAL_SECONDS-60,"second_factor_method":"totp",
    })
}

pub fn fleet_claims(person: FixturePerson, issuer: &str, now: i64, jkt: &str) -> Value {
    let mut claims = authority_claims(person, issuer, ADMIN_AUDIENCE, now);
    claims.as_object_mut().unwrap().extend([
        ("exp".to_owned(), json!(now + 300)),
        ("token_profile".to_owned(), json!("person-fleet")),
        ("sid".to_owned(), json!(person.session)),
        ("client_id".to_owned(), json!(CLIENT_ID)),
        ("cnf".to_owned(), json!({"jkt":jkt})),
    ]);
    claims
}

pub(super) fn verify_dpop(
    proof: &str,
    credential: &FixtureCredential,
    method: &str,
    url: &str,
    at: i64,
    access_token: Option<&str>,
) -> Option<uuid::Uuid> {
    verify_dpop_key(
        proof,
        &credential.public_key,
        &credential.jkt,
        method,
        url,
        at,
        access_token,
    )
}

fn akp_thumbprint(encoded_public: &str) -> String {
    let canonical = format!(r#"{{"alg":"ML-DSA-65","kty":"AKP","pub":"{encoded_public}"}}"#);
    sha256_url(canonical.as_bytes())
}

fn canonical_bytes(encoded: &str) -> Option<Vec<u8>> {
    let bytes = B64.decode(encoded).ok()?;
    (B64.encode(&bytes) == encoded).then_some(bytes)
}

pub fn verify_dpop_key(
    proof: &str,
    public_key: &[u8],
    jkt: &str,
    method: &str,
    url: &str,
    at: i64,
    access_token: Option<&str>,
) -> Option<uuid::Uuid> {
    if proof.len() > 12_288 {
        return None;
    }
    let (signing_input, signature) = proof.rsplit_once('.')?;
    let (header, claims) = signing_input.split_once('.')?;
    if claims.contains('.') {
        return None;
    }
    let header: Value = serde_json::from_slice(&canonical_bytes(header)?).ok()?;
    let claims: Value = serde_json::from_slice(&canonical_bytes(claims)?).ok()?;
    let signature = canonical_bytes(signature)?;
    let jwk = header.get("jwk")?;
    let encoded_public = jwk.get("pub")?.as_str()?;
    if signature.len() != 3_309
        || header.as_object()?.len() != 3
        || header.get("typ")? != "dpop+jwt"
        || header.get("alg")? != "ML-DSA-65"
        || jwk.as_object()?.len() != 3
        || jwk.get("alg")? != "ML-DSA-65"
        || jwk.get("kty")? != "AKP"
        || public_key.len() != 1_952
        || canonical_bytes(encoded_public)? != public_key
        || akp_thumbprint(encoded_public) != jkt
        || claims.get("htm")?.as_str()? != method
        || claims.get("htu")?.as_str()? != url
        || claims.get("iat")?.as_i64()? != at
        || claims.get("intent").is_some()
        || claims.get("ath")
            != access_token
                .map(|token| Value::String(sha256_url(token.as_bytes())))
                .as_ref()
    {
        return None;
    }
    UnparsedPublicKey::new(&ML_DSA_65, public_key)
        .verify(signing_input.as_bytes(), &signature)
        .ok()?;
    let id: uuid::Uuid = claims.get("jti")?.as_str()?.parse().ok()?;
    (id.get_version_num() == 7).then_some(id)
}

pub fn sha256_url(bytes: &[u8]) -> String {
    B64.encode(digest(&SHA256, bytes))
}

fn segment(value: &Value) -> String {
    B64.encode(serde_json::to_vec(value).unwrap())
}

pub fn decode_segment(value: &str) -> Option<Value> {
    serde_json::from_slice(&B64.decode(value).ok()?).ok()
}
