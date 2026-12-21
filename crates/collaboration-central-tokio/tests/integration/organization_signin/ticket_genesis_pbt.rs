//! Model the one allowed genesis independently of the stored lifecycle.
//! Only the unpredictable kid is bound from a successful stage response.
use super::support::{A, Fixture, Result, WORKSPACE, number, signed, text};
use super::ticket_genesis::{NativePorts, claims};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use central_storage::SqlValue;
use collaboration_central_core::kek_ledger::{KekLedgerError, KekLedgerPort, KekReservation};
use collaboration_central_core::ticket_key_custody::{
    CentralRevocationEvent, GenesisCustody, GenesisStageOutcome, IssuedTicket,
    TicketKeyCustodyError as Error, TicketKeyLifecycle, TicketKeyOwnerCache,
    issue_workspace_capability_ticket_with_genesis, list_revocation_log,
    read_validated_key_set_snapshot, retire_ticket_signing_key, revoke_ticket_signing_key,
    stage_genesis_ticket_signing_key_if_pending,
};
use collaboration_central_tokio::{NativeFleetRegistry, NativeMlDsa65, NativeMlDsa65SigningKey};
use fleet_runtime_ports::{Clock, MlDsa65Verification, SignatureValidity};
use hegel::generators as gs;
use std::collections::BTreeMap;
use std::time::Duration;
use workspace_capability_ticket::{
    AuthorityContext, SignatureCheckOutcome, prepare_ticket_verification,
};

#[derive(Clone, Copy, Debug)]
enum Action {
    Stage,
    Issue,
    Advance(u32),
    Revoke,
    Retire,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Absent,
    Pending,
    Staged,
    Active,
    Revoked,
    Retired,
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Advanced,
    Staged,
    NotPending,
    Issued,
    Revoked,
    Retired,
    Refused(Error),
}

struct Model {
    phase: Phase,
    now: i64,
    kid: Option<String>,
    staged_at: Option<i64>,
    activated_at: Option<i64>,
    watermark: Option<i64>,
    events: Vec<&'static str>,
}

impl Model {
    fn new(pending: bool) -> Self {
        Self {
            phase: if pending {
                Phase::Pending
            } else {
                Phase::Absent
            },
            now: signed::NOW_SECONDS * 1000,
            kid: None,
            staged_at: None,
            activated_at: None,
            watermark: None,
            events: Vec::new(),
        }
    }

    fn target(&self) -> &str {
        self.kid.as_deref().unwrap_or(WORKSPACE)
    }

    fn too_early(&self, start: i64) -> Reply {
        Reply::Refused(Error::StageIntervalNotElapsed {
            kid: self.target().to_owned(),
            now_ms: self.now,
            earliest_activate_at_ms: start + 600_000,
        })
    }

    fn invalid_transition(&self) -> Reply {
        Reply::Refused(Error::InvalidLifecycleTransition {
            kid: self.target().to_owned(),
            lifecycle: if self.phase == Phase::Retired {
                TicketKeyLifecycle::Retired
            } else {
                TicketKeyLifecycle::Revoked
            },
        })
    }

    // Predict from the previous state and the input, before inspecting any product reply.
    fn predict(&mut self, action: Action) -> Reply {
        match action {
            Action::Advance(ms) => {
                self.now += i64::from(ms);
                Reply::Advanced
            }
            Action::Stage | Action::Issue if self.phase == Phase::Pending => {
                self.phase = Phase::Staged;
                self.staged_at = Some(self.now);
                self.events.push("ticket_key_staged");
                Reply::Staged
            }
            Action::Stage => Reply::NotPending,
            Action::Issue => {
                if matches!(self.phase, Phase::Revoked | Phase::Retired)
                    && self.activated_at.is_none()
                {
                    return self.invalid_transition();
                }
                if !matches!(self.phase, Phase::Staged | Phase::Active) {
                    return Reply::Refused(Error::NoActiveSigningKey);
                }
                if let Some(start) = self.staged_at
                    && self.now - start < 600_000
                {
                    return self.too_early(start);
                }
                if self.phase == Phase::Staged {
                    self.activated_at = Some(self.now);
                    self.phase = Phase::Active;
                    self.events.push("ticket_key_activated");
                }
                self.watermark = Some(self.now + 300_000);
                Reply::Issued
            }
            Action::Retire | Action::Revoke if self.kid.is_none() => {
                Reply::Refused(Error::KeyNotFound {
                    kid: self.target().to_owned(),
                })
            }
            Action::Revoke if self.phase != Phase::Revoked => {
                self.phase = Phase::Revoked;
                self.events.push("ticket_key_revoked");
                Reply::Revoked
            }
            Action::Retire if matches!(self.phase, Phase::Staged | Phase::Active) => {
                if let Some(expiry) = self.watermark
                    && self.now <= expiry + 30_000
                {
                    return Reply::Refused(Error::RetireWindowNotElapsed {
                        kid: self.target().to_owned(),
                        now_ms: self.now,
                        cutoff_ms: expiry + 30_000,
                    });
                }
                self.phase = Phase::Retired;
                self.events.push("ticket_key_retired");
                Reply::Retired
            }
            Action::Retire | Action::Revoke => self.invalid_transition(),
        }
    }

    async fn check_store(&self, f: &Fixture, ports: &NativePorts) -> Result {
        let custody = ports.custody();
        let provenance = "SELECT id, singleton_slot, organization_id, status, genesis_kid
            FROM ticket_signing_genesis_state";
        let key_rows = "SELECT id, organization_id, lifecycle, lifecycle_generation, staged_at_ms,
            activated_at_ms, last_issued_expires_at_ms, public_key FROM ticket_signing_keys";
        let state = f.rows(A, provenance, vec![]).await?;
        let keys = f.rows(A, key_rows, vec![]).await?;
        let log = list_revocation_log(custody.store).await?;
        let reservations = custody.ledger.reservations_committed(1).await?;
        if custody.clock.now().unix_millis() != self.now
            || reservations != u64::from(self.kid.is_some())
        {
            return Err("clock or reservation count diverged".into());
        }
        let status = match self.phase {
            Phase::Absent => None,
            Phase::Pending => Some("pending_stage"),
            _ if self.activated_at.is_none() => Some("staged"),
            _ => Some("activated"),
        };
        let expected_state = status.map(|s| {
            vec![
                text(A),
                text("org"),
                text(A),
                text(s),
                self.kid.as_ref().map_or(SqlValue::Null, text),
            ]
        });
        if state.as_slice() != expected_state.as_slice() {
            return Err("wrong provenance or key identity".into());
        }
        if !log
            .iter()
            .map(|row| row.event.event_kind())
            .eq(self.events.iter().copied())
            || log
                .iter()
                .any(|row| row.event.ticket_key_id() != self.kid.as_deref())
        {
            return Err("wrong number, order or binding of lifecycle events".into());
        }
        let Some(kid) = &self.kid else {
            return if keys.is_empty() {
                Ok(())
            } else {
                Err("invented a first key".into())
            };
        };
        let lifecycle = match self.phase {
            Phase::Staged => "staged",
            Phase::Active => "active",
            Phase::Revoked => "revoked",
            Phase::Retired => "retired",
            Phase::Absent | Phase::Pending => return Err("model has an unexpected key".into()),
        };
        let Some(CentralRevocationEvent::TicketKeyStaged {
            public_key_b64url, ..
        }) = log.first().map(|row| &row.event)
        else {
            return Err("missing stage".into());
        };
        let millis = |v: Option<i64>| {
            v.map(number)
                .transpose()
                .map(|value| value.unwrap_or(SqlValue::Null))
        };
        if keys
            != [vec![
                text(kid),
                text(A),
                text(lifecycle),
                number(self.events.len().try_into()?)?,
                millis(self.staged_at)?,
                millis(self.activated_at)?,
                millis(self.watermark)?,
                SqlValue::Blob(URL_SAFE_NO_PAD.decode(public_key_b64url)?),
            ]]
        {
            return Err("key count, generation, times, lifecycle or public key diverged".into());
        }
        Ok(())
    }
}

async fn verify_issued(ports: &NativePorts, ticket: &IssuedTicket, expected_kid: &str) -> Result {
    let c = ports.custody();
    let snapshot = read_validated_key_set_snapshot(
        c.store,
        None,
        c.signing,
        c.key_wrap,
        c.keks,
        c.organization,
    )
    .await?;
    let expected = claims(c.clock)?;
    let context = AuthorityContext::for_daemon(
        A.parse()?,
        expected.person_id,
        expected.machine_id,
        &snapshot.key_set,
    );
    let pending =
        prepare_ticket_verification(ticket.token.as_bytes(), &context, expected.issued_at_ms)?;
    if ticket.kid != expected_kid
        || NativeMlDsa65
            .verify_ml_dsa_65(
                pending.public_key(),
                pending.signed_message(),
                pending.signature(),
            )
            .await
            .map_err(|_| "native ML-DSA verifier failed")?
            != SignatureValidity::Valid
    {
        return Err("wrong issuer or invalid signature".into());
    }
    let verified = pending.finish(SignatureCheckOutcome::Valid)?;
    if verified.body().expires_at_ms() != expected.expires_at_ms
        || verified.body().grants() != expected.grants
    {
        return Err("signed claims changed".into());
    }
    Ok(())
}

async fn exercise_step(
    f: &Fixture,
    ports: &NativePorts,
    model: &mut Model,
    action: Action,
) -> Result {
    let c = ports.custody();
    let prior = model.phase;
    let mut expected = model.predict(action);
    let mut wakes = 0;
    let no_cache = None::<&TicketKeyOwnerCache<NativeMlDsa65SigningKey>>;
    let actual = match action {
        Action::Advance(ms) => {
            f.clock.advance(Duration::from_millis(ms.into())).await?;
            Reply::Advanced
        }
        Action::Stage => match stage_genesis_ticket_signing_key_if_pending(&c).await? {
            GenesisStageOutcome::NotPending => Reply::NotPending,
            GenesisStageOutcome::Staged {
                receipt,
                staged_at_ms,
            } => {
                if expected != Reply::Staged || staged_at_ms != model.now || receipt.log_seq != 1 {
                    return Err("unexpected stage receipt".into());
                }
                model.kid = Some(receipt.kid);
                Reply::Staged
            }
        },
        Action::Issue => {
            let issued =
                issue_workspace_capability_ticket_with_genesis(&c, None, &claims(c.clock)?, || {
                    wakes += 1
                })
                .await;
            if expected == Reply::Staged {
                let Err(Error::StageIntervalNotElapsed { kid, .. }) = &issued else {
                    return Err("first demand must stage and wait".into());
                };
                model.kid = Some(kid.clone());
                expected = model.too_early(model.now);
            }
            match issued {
                Ok(ticket) => {
                    verify_issued(ports, &ticket, model.target()).await?;
                    Reply::Issued
                }
                Err(error) => Reply::Refused(error),
            }
        }
        Action::Revoke => revoke_ticket_signing_key(
            c.store,
            no_cache,
            c.organization,
            model.target(),
            c.clock,
            c.ids,
        )
        .await
        .map_or_else(Reply::Refused, |_| Reply::Revoked),
        Action::Retire => retire_ticket_signing_key(
            c.store,
            no_cache,
            c.organization,
            model.target(),
            c.clock,
            c.ids,
        )
        .await
        .map_or_else(Reply::Refused, |_| Reply::Retired),
    };
    let notify = matches!(action, Action::Issue) && prior != model.phase;
    if actual != expected || wakes != usize::from(notify) {
        return Err(format!(
            "{action:?} from {prior:?}: expected {expected:?}, observed {actual:?}, wakes {wakes}"
        )
        .into());
    }
    model.check_store(f, ports).await
}

// Mix unconstrained commands with generated paths to the two time fences.
// The latter prevent rare retire-after-issue histories from depending on luck.
fn draw_genesis_history(tc: &hegel::TestCase, pending: bool) -> Vec<Action> {
    use Action::{Advance, Issue, Retire, Revoke, Stage};
    let mut actions = Vec::new();
    let arbitrary = || {
        tc.draw(gs::sampled_from(vec![
            Stage,
            Issue,
            Issue,
            Revoke,
            Retire,
            Advance(tc.draw(gs::integers::<u32>())),
            Advance(0),
            Advance(599_999),
            Advance(600_000),
            Advance(330_000),
        ]))
    };
    if pending && tc.draw(gs::booleans()) {
        let early = tc.draw(gs::integers::<u32>().max_value(599_999));
        let extra = tc.draw(gs::sampled_from(vec![
            0,
            1,
            tc.draw(gs::integers::<u32>().max_value(900_000)),
        ]));
        actions.push(Advance(tc.draw(gs::integers::<u32>())));
        actions.push(if tc.draw(gs::booleans()) {
            Stage
        } else {
            Issue
        });
        actions.extend([Advance(early), Issue, Stage]);
        if tc.draw(gs::integers::<u8>().max_value(3)) == 1 {
            actions.push(if tc.draw(gs::booleans()) {
                Revoke
            } else {
                Retire
            });
        }
        actions.extend([Advance(600_000 - early + extra), Issue]);
        if tc.draw(gs::booleans()) {
            actions.push(Revoke);
        } else {
            actions.extend([Advance(330_000), Retire, Advance(1), Retire]);
        }
        actions.extend([Stage, Issue]);
    } else {
        actions.extend([arbitrary(), Issue, Stage]);
    }
    for _ in 0..tc.draw(gs::integers::<u8>().min_value(4).max_value(14)) {
        actions.push(arbitrary());
    }
    actions
}

#[test]
fn genesis_generated_histories_match_the_durable_model() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = BTreeMap::from([
        ("staged", 0),
        ("stage_not_pending", 0),
        ("too_early", 0),
        ("activated", 0),
        ("terminal_refused", 0),
        ("absent_refused", 0),
    ]);
    hegel::Hegel::new(|tc| {
        let pending = tc.draw(gs::integers::<u8>().max_value(3)) != 1;
        let actions = draw_genesis_history(&tc, pending);
        runtime.block_on(async {
            let fixture = Fixture::new().await.unwrap();
            if pending {
                let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
                assert_eq!(fixture.provision(A, &stamp).await.unwrap().status, 200);
            }
            let ports = NativePorts::open(&fixture).await.unwrap();
            let mut model = Model::new(pending);
            model.check_store(&fixture, &ports).await.unwrap();
            for action in actions {
                let before = model.phase;
                exercise_step(&fixture, &ports, &mut model, action)
                    .await
                    .unwrap();
                let bin = match (action, before, model.phase) {
                    (_, Phase::Pending, Phase::Staged) => "staged",
                    (Action::Stage, _, _) => "stage_not_pending",
                    (Action::Issue, Phase::Staged, Phase::Staged) => "too_early",
                    (Action::Issue, Phase::Staged, Phase::Active) => "activated",
                    (Action::Issue, Phase::Revoked | Phase::Retired, _)
                        if model.activated_at.is_some() =>
                    {
                        "terminal_refused"
                    }
                    (Action::Issue, Phase::Absent, _) => "absent_refused",
                    _ => continue,
                };
                *reached.get_mut(bin).unwrap() += 1;
            }
            fixture.close().await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(48))
    .run();
    eprintln!("Genesis campaign (48 cases): {reached:?}");
    assert!(reached.values().all(|count| *count > 0), "{reached:?}");
}

// A start barrier alone could let one request finish before the second precheck.
// Wait after both durable reservations, outside the organization transaction.
struct RacingLedger<'a> {
    ledger: &'a NativeFleetRegistry,
    reserved: tokio::sync::Barrier,
}

impl KekLedgerPort for RacingLedger<'_> {
    async fn reserve(
        &self,
        generation: u32,
    ) -> std::result::Result<KekReservation, KekLedgerError> {
        let receipt = self.ledger.reserve(generation).await?;
        self.reserved.wait().await;
        Ok(receipt)
    }

    async fn raise_write_floor(&self, generation: u32) -> std::result::Result<u32, KekLedgerError> {
        self.ledger.raise_write_floor(generation).await
    }

    async fn write_floor(&self) -> std::result::Result<u32, KekLedgerError> {
        self.ledger.write_floor().await
    }

    async fn reservations_committed(
        &self,
        generation: u32,
    ) -> std::result::Result<u64, KekLedgerError> {
        self.ledger.reservations_committed(generation).await
    }
}

#[tokio::test]
async fn genesis_two_reserved_stagers_publish_one_key_and_one_event() {
    let f = Fixture::new().await.unwrap();
    let stamp = signed::stamp(A, signed::NOW_SECONDS).unwrap();
    assert_eq!(f.provision(A, &stamp).await.unwrap().status, 200);
    let ports = NativePorts::open(&f).await.unwrap();
    let c = ports.custody();
    let ledger = RacingLedger {
        ledger: c.ledger,
        reserved: tokio::sync::Barrier::new(2),
    };
    let racing = GenesisCustody {
        ledger: &ledger,
        store: c.store,
        keks: c.keks,
        signing: c.signing,
        key_wrap: c.key_wrap,
        organization: c.organization,
        clock: c.clock,
        ids: c.ids,
    };
    let stage = || stage_genesis_ticket_signing_key_if_pending(&racing);
    let (a, b) = tokio::join!(stage(), stage());
    let receipt = match (a.unwrap(), b.unwrap()) {
        (GenesisStageOutcome::Staged { receipt, .. }, GenesisStageOutcome::NotPending)
        | (GenesisStageOutcome::NotPending, GenesisStageOutcome::Staged { receipt, .. }) => receipt,
        _ => panic!("expected one staged key and one clean no-op"),
    };
    assert_eq!(ledger.reservations_committed(1).await.unwrap(), 2);
    assert_eq!(
        f.rows(A, "SELECT id, lifecycle FROM ticket_signing_keys", vec![])
            .await
            .unwrap(),
        [vec![text(&receipt.kid), text("staged")]]
    );
    assert_eq!(
        f.rows(
            A,
            "SELECT genesis_kid, status FROM ticket_signing_genesis_state",
            vec![]
        )
        .await
        .unwrap(),
        [vec![text(&receipt.kid), text("staged")]]
    );
    let log = list_revocation_log(c.store).await.unwrap();
    let [entry] = log.as_slice() else {
        panic!("expected exactly one durable event")
    };
    assert_eq!(entry.seq, receipt.log_seq);
    assert_eq!(
        entry.event,
        CentralRevocationEvent::TicketKeyStaged {
            kid: receipt.kid,
            public_key_b64url: URL_SAFE_NO_PAD.encode(receipt.derived_public_key.as_ref()),
        }
    );
    f.close().await.unwrap();
}
