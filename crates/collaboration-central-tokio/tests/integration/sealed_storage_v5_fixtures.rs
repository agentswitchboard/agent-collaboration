use aws_lc_rs::encoding::AsRawBytes as _;
use aws_lc_rs::signature::{ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use collaboration_central_conformance::crypto_port_vectors as vectors;
use collaboration_central_core::storage_secret_scanner::{
    SecretScanTargets, scan_bytes_for_secrets,
};
use collaboration_central_core::{
    ticket_key_custody::TicketIssuanceClaims, ticket_key_envelope::KekDocument,
};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, SyncTime};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use std::{fs, path::Path};
use uuid::Uuid;
use workspace_capability_ticket::{
    MachineId, PersonId, WorkspaceGrant, WorkspaceId, WorkspacePermissions,
};

pub(super) const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
pub(super) const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
pub(super) const BASE_MS: i64 = 1_861_920_000_000;

#[derive(Clone)]
pub(super) struct HeldClock(Arc<AtomicI64>);

impl HeldClock {
    pub(super) fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }

    pub(super) fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }

    pub(super) fn advance(&self, delta_ms: i64) -> i64 {
        self.0.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }
}

impl Clock for HeldClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

pub(super) fn org_id(suffix: &str) -> OrganizationId {
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000005{suffix}\""))
        .expect("org id")
}

pub(super) fn pinned_vector_kek_doc() -> KekDocument {
    let kek_id = std::str::from_utf8(&vectors::ENVELOPE_V1_KEK_ID_ASCII).expect("utf8");
    let raw = format!(
        r#"[{{"kek_id":"{kek_id}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode(vectors::ENVELOPE_V1_KEK),
    );
    KekDocument::parse_json(&raw).expect("vector kek doc")
}

pub(super) fn phase1_kek_doc() -> KekDocument {
    let raw = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"read"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("phase 1 doc")
}

pub(super) fn phase2_kek_doc() -> KekDocument {
    let raw = format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"read"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("phase 2 doc")
}

pub(super) fn missing_kek1_doc() -> KekDocument {
    let raw = format!(
        r#"[{{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x22u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("missing kek1 doc")
}

pub(super) fn sample_claims(issued_at_ms: i64, expires_at_ms: i64) -> TicketIssuanceClaims {
    let person_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000901").expect("person");
    let machine_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000902").expect("machine");
    let ws_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000000903").expect("workspace");
    TicketIssuanceClaims {
        person_id: PersonId::from_bytes(*person_uuid.as_bytes()).expect("person"),
        machine_id: MachineId::from_bytes(*machine_uuid.as_bytes()).expect("machine"),
        issued_at_ms: u64::try_from(issued_at_ms).expect("u64"),
        expires_at_ms: u64::try_from(expires_at_ms).expect("u64"),
        organization_revision: 1,
        person_revision: 1,
        grants: vec![WorkspaceGrant {
            workspace_id: WorkspaceId::from_bytes(*ws_uuid.as_bytes()).expect("ws"),
            permissions: WorkspacePermissions::from_byte(0b0000_0001).expect("read"),
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }],
    }
}

pub(super) fn fixed_seed_scan_targets() -> SecretScanTargets {
    // Separate synthetic aws-lc-rs key pair to obtain the real 4,032-byte FIPS 204
    // expanded private key (never exposed by the product signing handle).
    let synthetic = PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &vectors::ML_DSA_65_FIXED_SEED)
        .expect("synthetic ML-DSA-65 key pair");
    let expanded = synthetic
        .private_key()
        .as_raw_bytes()
        .expect("expanded private key")
        .as_ref()
        .to_vec();
    assert_eq!(expanded.len(), 4_032);
    SecretScanTargets {
        raw_seed: vectors::ML_DSA_65_FIXED_SEED,
        expanded_private_key: expanded,
        pkcs8_seed_form: vectors::ML_DSA_65_FIXED_SEED_PKCS8_SEED_FORM.to_vec(),
    }
}

pub(super) fn scan_sqlite_trio(db_path: &Path, cut_label: &str, targets: &SecretScanTargets) {
    let wal_path = db_path.with_extension("sqlite-wal");
    let shm_path = db_path.with_extension("sqlite-shm");
    for (suffix, path) in [("db", db_path), ("wal", &wal_path), ("shm", &shm_path)] {
        if path.exists() {
            let bytes = fs::read(path).expect("read sqlite persistence file");
            let hits = scan_bytes_for_secrets(&format!("{cut_label}:{suffix}"), &bytes, targets);
            assert!(
                hits.is_empty(),
                "secret material leaked in {cut_label}:{suffix}: {hits:?}"
            );
        }
    }
}
