use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_storage::{SqlValue, Statement};
use collaboration_central_core::{
    ticket_key_custody::TicketIssuanceClaims, ticket_key_envelope::KekDocument,
};
use collaboration_central_tokio::NativeMlDsa65;
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{Clock, SyncTime};
use fleet_runtime_ports::{MlDsa65Verification as _, SignatureValidity};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use uuid::Uuid;
use workspace_capability_ticket::{
    AuthorityContext, OrganizationId as TicketOrgId, SignatureCheckOutcome,
    prepare_ticket_verification,
};
use workspace_capability_ticket::{
    MachineId, PersonId, WorkspaceGrant, WorkspaceId, WorkspacePermissions,
};

pub(super) const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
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
    serde_json::from_str(&format!("\"0195c1e0-0000-7000-8000-0000000003{suffix}\""))
        .expect("org id")
}

pub(super) fn kek_doc() -> KekDocument {
    let raw = format!(
        r#"[{{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}}]"#,
        URL_SAFE_NO_PAD.encode([0x33u8; 32]),
    );
    KekDocument::parse_json(&raw).expect("valid kek doc")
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

pub(super) async fn read_watermark(
    store: &collaboration_central_tokio::ObjectStorage,
    kid: &str,
) -> Option<i64> {
    let out = store
        .read(Statement {
            sql: "SELECT last_issued_expires_at_ms FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(kid.to_owned())],
        })
        .await
        .expect("read watermark");
    match out.rows.first().and_then(|r| r.first()) {
        Some(SqlValue::Integer(v)) => Some(v.get()),
        _ => None,
    }
}

pub(super) async fn verify_issued_token_with_snapshot(
    token: &str,
    org: &OrganizationId,
    claims: &TicketIssuanceClaims,
    key_set: &workspace_capability_ticket::ValidatedTicketKeySet,
    now_ms: i64,
) {
    let org_uuid = Uuid::parse_str(org.as_str()).expect("org uuid");
    let ctx = AuthorityContext::for_daemon(
        TicketOrgId::from_bytes(*org_uuid.as_bytes()).expect("org"),
        claims.person_id,
        claims.machine_id,
        key_set,
    );
    let pending = prepare_ticket_verification(
        token.as_bytes(),
        &ctx,
        u64::try_from(now_ms).expect("now u64"),
    )
    .expect("ticket passes §1.2 and §1.3 checks");
    let validity = NativeMlDsa65
        .verify_ml_dsa_65(
            pending.public_key(),
            pending.signed_message(),
            pending.signature(),
        )
        .await
        .expect("verify runs");
    assert_eq!(validity, SignatureValidity::Valid);
    let _verified = pending
        .finish(SignatureCheckOutcome::Valid)
        .expect("ticket verifies");
}
