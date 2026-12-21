use super::*;

pub(super) const KEK_ID_1: &str = "0195c1e0-0000-7000-8000-000000000001";
pub(super) const KEK_ID_2: &str = "0195c1e0-0000-7000-8000-000000000002";
pub(super) const BASE_TIME_MS: i64 = 1_861_920_000_000;

#[derive(Clone)]
pub(super) struct HeldClock(Arc<AtomicI64>);

impl HeldClock {
    pub(super) fn new(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }

    pub(super) fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }

    pub(super) fn advance(&self, delta_ms: i64) -> i64 {
        self.0.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }
}

impl Clock for HeldClock {
    fn now(&self) -> SyncTime {
        SyncTime::from_unix_millis(self.now_ms())
    }
}

#[derive(Clone)]
pub(super) struct OracleKey {
    pub(super) kid: String,
    pub(super) public_key: Box<MlDsa65PublicKey>,
    pub(super) lifecycle: TicketKeyLifecycle,
    pub(super) lifecycle_generation: i64,
    pub(super) staged_at_ms: i64,
    pub(super) last_issued_expires_at_ms: Option<i64>,
    pub(super) kek_generation: u32,
}

pub(super) struct CustodyOracle {
    pub(super) keys: BTreeMap<String, OracleKey>,
    pub(super) log_seq: i64,
    pub(super) now_ms: i64,
    pub(super) ledger_floor: u32,
    pub(super) org_floor: u32,
    pub(super) active_kek_gen: u32,
    pub(super) reservations: BTreeMap<u32, u64>,
}

impl CustodyOracle {
    pub(super) fn new(start_ms: i64) -> Self {
        Self {
            keys: BTreeMap::new(),
            log_seq: 0,
            now_ms: start_ms,
            ledger_floor: 0,
            org_floor: 0,
            active_kek_gen: 1,
            reservations: BTreeMap::new(),
        }
    }

    pub(super) fn spend_reservation(&mut self, generation: u32) {
        *self.reservations.entry(generation).or_insert(0) += 1;
    }

    pub(super) fn active_kid(&self) -> Option<String> {
        self.keys
            .values()
            .find(|k| k.lifecycle == TicketKeyLifecycle::Active)
            .map(|k| k.kid.clone())
    }

    pub(super) fn staged_kids(&self) -> Vec<String> {
        self.keys
            .values()
            .filter(|k| k.lifecycle == TicketKeyLifecycle::Staged)
            .map(|k| k.kid.clone())
            .collect()
    }

    pub(super) fn retirable_candidates(&self) -> Vec<String> {
        self.keys
            .values()
            .filter(|k| {
                matches!(
                    k.lifecycle,
                    TicketKeyLifecycle::Staged
                        | TicketKeyLifecycle::Active
                        | TicketKeyLifecycle::Grace
                )
            })
            .map(|k| k.kid.clone())
            .collect()
    }

    pub(super) fn watermarked_retirable_candidates(&self) -> Vec<String> {
        self.keys
            .values()
            .filter(|k| {
                k.last_issued_expires_at_ms.is_some()
                    && matches!(
                        k.lifecycle,
                        TicketKeyLifecycle::Staged
                            | TicketKeyLifecycle::Active
                            | TicketKeyLifecycle::Grace
                    )
            })
            .map(|k| k.kid.clone())
            .collect()
    }

    pub(super) fn revocable_candidates(&self) -> Vec<String> {
        self.keys
            .values()
            .filter(|k| k.lifecycle != TicketKeyLifecycle::Revoked)
            .map(|k| k.kid.clone())
            .collect()
    }

    pub(super) fn expected_published_keys(
        &self,
    ) -> Vec<(String, TicketKeyLifecycle, Box<MlDsa65PublicKey>)> {
        self.keys
            .values()
            .filter(|k| {
                matches!(
                    k.lifecycle,
                    TicketKeyLifecycle::Staged
                        | TicketKeyLifecycle::Active
                        | TicketKeyLifecycle::Grace
                )
            })
            .map(|k| (k.kid.clone(), k.lifecycle, k.public_key.clone()))
            .collect()
    }

    pub(super) fn build_oracle_key_set(&self) -> ValidatedTicketKeySet {
        let entries: Vec<TicketKeyEntry> = self
            .expected_published_keys()
            .into_iter()
            .map(|(kid, lc, pk)| {
                let uuid = Uuid::parse_str(&kid).expect("oracle kid uuid");
                TicketKeyEntry {
                    kid: TicketKeyId::from_bytes(*uuid.as_bytes()).expect("kid v7"),
                    algorithm: KeyAlgorithm::MlDsa65,
                    purpose: KeyPurpose::WorkspaceCapabilityTicket,
                    state: lc.to_ticket_key_state(),
                    public_key: pk.to_vec(),
                    validation: KeyValidationStatus::ValidatedByUnwrapAndDerive,
                }
            })
            .collect();
        ValidatedTicketKeySet::try_new(u64::try_from(self.log_seq).expect("u64 seq"), entries)
            .expect("oracle key set valid")
    }
}

pub(super) fn kek_doc_phase1() -> KekDocument {
    KekDocument::parse_json(&format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"write"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"read"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11_u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22_u8; 32]),
    ))
    .expect("phase1 kek doc")
}

pub(super) fn kek_doc_phase2() -> KekDocument {
    KekDocument::parse_json(&format!(
        r#"[
            {{"kek_id":"{KEK_ID_1}","generation":1,"key_b64url":"{}","role":"read"}},
            {{"kek_id":"{KEK_ID_2}","generation":2,"key_b64url":"{}","role":"write"}}
        ]"#,
        URL_SAFE_NO_PAD.encode([0x11_u8; 32]),
        URL_SAFE_NO_PAD.encode([0x22_u8; 32]),
    ))
    .expect("phase2 kek doc")
}

pub(super) fn make_claims(issued_at_ms: i64, ttl_ms: i64) -> TicketIssuanceClaims {
    let person_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000001001").expect("person");
    let machine_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000001002").expect("machine");
    let ws_uuid = Uuid::parse_str("0195c1e0-0000-7000-8000-000000001003").expect("ws");
    TicketIssuanceClaims {
        person_id: PersonId::from_bytes(*person_uuid.as_bytes()).expect("person"),
        machine_id: MachineId::from_bytes(*machine_uuid.as_bytes()).expect("machine"),
        issued_at_ms: u64::try_from(issued_at_ms).expect("u64"),
        expires_at_ms: u64::try_from(issued_at_ms + ttl_ms).expect("u64"),
        organization_revision: 1,
        person_revision: 1,
        grants: vec![WorkspaceGrant {
            workspace_id: TicketWorkspaceId::from_bytes(*ws_uuid.as_bytes()).expect("ws"),
            permissions: WorkspacePermissions::from_byte(0b0000_0011).expect("rw"),
            workspace_auth_epoch: 1,
            allowance_generation: 1,
        }],
    }
}

pub(super) async fn read_watermark(store: &ObjectStorage, kid: &str) -> Option<i64> {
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

pub(super) async fn assert_key_secret_cleared(store: &ObjectStorage, kid: &str, expected_lc: &str) {
    let out = store
        .read(Statement {
            sql: "SELECT wrapped_seed IS NULL, kek_id IS NULL, lifecycle FROM ticket_signing_keys WHERE id = ?",
            args: vec![SqlValue::Text(kid.to_owned())],
        })
        .await
        .expect("read cleared row");
    assert_eq!(
        out.rows.first(),
        Some(&vec![
            SqlValue::Integer(central_storage::SafeInteger::new(1).expect("1")),
            SqlValue::Integer(central_storage::SafeInteger::new(1).expect("1")),
            SqlValue::Text(expected_lc.to_owned()),
        ])
    );
}

pub(super) async fn assert_snapshot_matches_oracle(
    store: &ObjectStorage,
    cache: &TicketKeyOwnerCache<NativeMlDsa65SigningKey>,
    keks: &KekDocument,
    org: &OrganizationId,
    oracle: &CustodyOracle,
) {
    let snap = read_validated_key_set_snapshot(
        store,
        Some(cache),
        &NativeMlDsa65,
        &NativeSeedKeyWrap,
        keks,
        org,
    )
    .await
    .expect("snapshot succeeds");
    assert_eq!(snap.cut_seq, oracle.log_seq);
    assert_eq!(
        snap.key_set.generation(),
        u64::try_from(oracle.log_seq).expect("u64 seq")
    );
    assert_eq!(snap.derived_keys, oracle.expected_published_keys());
}

pub(super) async fn assert_ledger_and_log_invariants(
    store: &ObjectStorage,
    ledger: &NativeFleetRegistry,
    oracle: &CustodyOracle,
) {
    let log = list_revocation_log(store).await.expect("revocation log");
    assert_eq!(
        i64::try_from(log.len()).expect("i64"),
        oracle.log_seq,
        "revocation log row count must match oracle log_seq"
    );
    if let Some(last) = log.last() {
        assert_eq!(last.seq, oracle.log_seq);
    }
    assert_eq!(
        ledger.write_floor().await.expect("ledger floor"),
        oracle.ledger_floor
    );
    for generation in [1_u32, 2_u32] {
        let expected = oracle.reservations.get(&generation).copied().unwrap_or(0);
        assert_eq!(
            ledger
                .reservations_committed(generation)
                .await
                .expect("ledger reservations"),
            expected,
            "ledger reservations for generation {generation} must match oracle"
        );
    }
}
