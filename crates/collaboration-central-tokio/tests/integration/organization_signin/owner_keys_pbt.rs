//! Generated owner histories against real organization storage, custody and issuance.
use super::support::{A, Fixture, REVISIONS, Result, person_floor, signed};
use super::ticket_genesis::{NativePorts, claims};
use collaboration_central_conformance::signin_fixtures::person_link::{
    install_floors, owner_keys::write,
};
use collaboration_central_core::{
    PersonLinkReply, PersonSocketAttachment,
    kek_ledger::KekLedgerPort,
    ticket_key_custody::{TicketKeyCustodyError, issue_workspace_capability_ticket_with_genesis},
};
use hegel::generators as gs;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

pub(super) async fn fixture(provenance: u8) -> Result<Fixture> {
    let f = Fixture::new().await?;
    if provenance == 2 {
        f.host
            .install_ticket_key_document(super::ticket_authority_edges::kek_document()?);
    }
    let stamp = signed::stamp(A, signed::NOW_SECONDS)?;
    assert_eq!(f.provision(A, &stamp).await?.status, 200);
    if provenance == 0 {
        f.apply(A, "DELETE FROM ticket_signing_genesis_state", vec![])
            .await?;
    }
    f.host
        .install_ticket_key_document(super::ticket_authority_edges::kek_document()?);
    install_floors(A, &async |path, body, _| {
        let r = f.post(path, body).await?;
        Ok((r.status, r.body))
    })
    .await?;
    Ok(f)
}

pub(super) async fn invoke(f: &Fixture, age: i64, body: Value) -> Result<Value> {
    let now = f.clock_time();
    let owner: PersonSocketAttachment = serde_json::from_value(json!({
        "connectionId":signed::fresh_request_id(now)?,"clientType":"web","personId":signed::OWNER,
        "sessionId":signed::SESSION,"organizationId":A,"permissions":["workspace:joinAny"],
        "authorizationSnapshotAtMs":now*1000,"authorizationSnapshotValidUntilMs":now*1000+250000,
        "personRevision":4,"organizationRevision":3,"sessionExpiresAtMs":now*1000+300000,
        "secondFactor":{"at":now-age,"method":"passkey"}
    }))?;
    let text = json!({"kind":"callCentral","correlationId":signed::fresh_request_id(now)?,
        "request":{"call":"organizationTicketSigningKeys","envelope":{"target":A,"body":body}}});
    match f
        .runtime(A)
        .await?
        .handle_person_link_text(&owner, &text.to_string())
        .await
        .answer?
    {
        PersonLinkReply::Reconnect => Ok(json!("reconnect")),
        PersonLinkReply::Frames(frames) => {
            let [frame] = frames.as_slice() else {
                return Err("expected one frame".into());
            };
            let wire = central_link_protocol::encode_text(
                frame,
                central_link_protocol::FrameDirection::ToRouter,
            )?;
            let decoded: Value = serde_json::from_str(&wire)?;
            Ok(decoded
                .pointer("/result/reply/envelope/body")
                .ok_or_else(|| format!("no owner answer: {decoded}"))?
                .clone())
        }
        _ => Err("expected an owner result".into()),
    }
}

#[derive(Debug, Clone, Copy)]
enum Action {
    Stage,
    Replay,
    Conflict,
    StaleTap,
    Activate,
    Retire,
    Revoke,
    Issue,
    Advance(u64),
    BumpFloor,
}

#[derive(Default)]
struct Model {
    now: u64,
    staged: Option<(String, u64)>,
    active: Option<String>,
    grace: Option<String>,
    lifecycle: BTreeMap<String, &'static str>,
    watermark: BTreeMap<String, u64>,
    replay: Option<(Value, Value)>,
    genesis: Option<String>,
}

impl Model {
    async fn check(&self, f: &Fixture) -> Result<()> {
        let listed = invoke(f, 61, json!({"operation":"list"})).await?;
        assert_eq!(listed.get("nowMs").ok_or("missing nowMs")?, self.now);
        let keys = listed
            .get("keys")
            .ok_or("missing keys")?
            .as_array()
            .ok_or("no keys")?;
        assert_eq!(keys.len(), self.lifecycle.len());
        for key in keys {
            let kid = key
                .get("kid")
                .ok_or("missing kid")?
                .as_str()
                .ok_or("no kid")?;
            assert_eq!(
                key.get("lifecycle").ok_or("missing lifecycle")?,
                *self.lifecycle.get(kid).ok_or("unexpected kid")?
            );
            assert_eq!(
                key.get("lastIssuedExpiresAtMs")
                    .ok_or("missing lastIssuedExpiresAtMs")?,
                &json!(self.watermark.get(kid))
            );
        }
        let state = f
            .rows(A, "SELECT status FROM ticket_signing_genesis_state", vec![])
            .await?;
        assert_eq!(
            state,
            self.genesis
                .iter()
                .map(|s| vec![super::support::text(s)])
                .collect::<Vec<_>>()
        );
        Ok(())
    }

    async fn step(
        &mut self,
        f: &Fixture,
        ports: &NativePorts,
        action: Action,
    ) -> Result<&'static str> {
        let t = f.clock_time();
        let bin = match action {
            Action::Stage => {
                let body = write(t, "stage", None)?;
                let result = invoke(f, 0, body.clone()).await?;
                if let Some((id, _)) = &self.staged {
                    assert_eq!(
                        result.get("reason").ok_or("missing reason")?,
                        &json!({"kind":"stagedKeyAlreadyExists","kid":id})
                    );
                    "staged_already_exists"
                } else {
                    assert_eq!(result.get("result").ok_or("missing result")?, "staged");
                    let id = result
                        .pointer("/key/kid")
                        .ok_or("missing key id")?
                        .as_str()
                        .ok_or("no kid")?
                        .to_owned();
                    self.lifecycle.insert(id.clone(), "staged");
                    self.staged = Some((id, self.now));
                    self.replay = Some((body, result));
                    if self.genesis.as_deref() == Some("pending_stage") {
                        self.genesis = None;
                    }
                    "staged"
                }
            }
            Action::Replay | Action::Conflict => {
                let Some((body, answer)) = &self.replay else {
                    return Ok("no_replay");
                };
                let ledger = f.host.fixture_fleet_registry();
                let before = ledger.reservations_committed(1).await?;
                let label = if matches!(action, Action::Replay) {
                    assert_eq!(invoke(f, 61, body.clone()).await?, *answer);
                    "stage_replay"
                } else {
                    let other = json!({"operation":"revoke","operationId":body.get("operationId").ok_or("missing operationId")?,"kid":answer.pointer("/key/kid").ok_or("missing key id")?});
                    assert_eq!(
                        invoke(f, 61, other)
                            .await?
                            .pointer("/reason/kind")
                            .ok_or("missing refusal")?,
                        "operationConflict"
                    );
                    "stage_conflict"
                };
                assert_eq!(ledger.reservations_committed(1).await?, before);
                label
            }
            Action::StaleTap => {
                assert_eq!(
                    invoke(f, 61, write(t, "stage", None)?)
                        .await?
                        .pointer("/reason/kind")
                        .ok_or("missing refusal")?,
                    "freshPasskeyRequired"
                );
                "fresh_passkey_refused"
            }
            Action::Activate => {
                let Some((kid, start)) = self.staged.clone() else {
                    return Ok("no_stage");
                };
                let result = invoke(f, 0, write(t, "activate", Some(&kid))?).await?;
                if self.now < start + 600000 {
                    assert_eq!(
                        result.get("reason").ok_or("missing reason")?,
                        &json!({"kind":"stageIntervalNotElapsed","kid":kid,"earliestActivateAtMs":start+600000})
                    );
                    "too_early_activate"
                } else {
                    assert_eq!(result.get("result").ok_or("missing result")?, "activated");
                    assert_eq!(
                        result
                            .get("gracedPreviousKid")
                            .ok_or("missing gracedPreviousKid")?,
                        &json!(self.active)
                    );
                    self.staged = None;
                    self.lifecycle.insert(kid.clone(), "active");
                    self.grace = self.active.replace(kid);
                    if self.genesis.as_deref() == Some("staged") {
                        self.genesis = Some("activated".into());
                    }
                    if let Some(old) = &self.grace {
                        self.lifecycle.insert(old.clone(), "grace");
                        "activated_with_grace"
                    } else {
                        "activated"
                    }
                }
            }
            Action::Retire | Action::Revoke => {
                let retire = matches!(action, Action::Retire);
                let target = if retire {
                    self.grace.clone().or(self.active.clone())
                } else {
                    self.active.clone()
                };
                let Some(kid) = target.or_else(|| self.staged.as_ref().map(|s| s.0.clone())) else {
                    return Ok("no_target");
                };
                let op = if retire { "retire" } else { "revoke" };
                let result = invoke(f, 0, write(t, op, Some(&kid))?).await?;
                if retire
                    && let Some(expiry) = self.watermark.get(&kid)
                    && self.now <= expiry + 30000
                {
                    assert_eq!(
                        result.get("reason").ok_or("missing reason")?,
                        &json!({"kind":"retireWindowNotElapsed","kid":kid,"earliestRetireAtMs":expiry+30001})
                    );
                    "retire_too_early"
                } else {
                    let terminal = if retire { "retired" } else { "revoked" };
                    assert_eq!(result.get("result").ok_or("missing result")?, terminal);
                    self.lifecycle.insert(kid.clone(), terminal);
                    if self.active.as_ref() == Some(&kid) {
                        self.active = None;
                    }
                    if self.grace.as_ref() == Some(&kid) {
                        self.grace = None;
                    }
                    if self.staged.as_ref().is_some_and(|s| s.0 == kid) {
                        self.staged = None;
                        if self.genesis.as_deref() == Some("staged") {
                            self.genesis = None;
                        }
                    }
                    terminal
                }
            }
            Action::Issue => {
                let custody = ports.custody();
                let result = issue_workspace_capability_ticket_with_genesis(
                    &custody,
                    None,
                    &claims(custody.clock)?,
                    || {},
                )
                .await;
                if let Some(id) = &self.active {
                    assert_eq!(result?.kid, *id);
                    self.watermark.insert(id.clone(), self.now + 300000);
                    "issued"
                } else {
                    assert!(matches!(
                        result,
                        Err(TicketKeyCustodyError::NoActiveSigningKey)
                    ));
                    "no_active"
                }
            }
            Action::Advance(ms) => {
                f.clock.advance(Duration::from_millis(ms)).await?;
                self.now += ms;
                "advanced"
            }
            Action::BumpFloor => {
                let bump = person_floor(A, signed::OWNER, signed::OWNER_SUBJECT, 5, "active");
                assert_eq!(f.post(REVISIONS, &bump).await?.status, 200);
                assert_eq!(invoke(f, 0, write(t, "stage", None)?).await?, "reconnect");
                return Ok("reconnect");
            }
        };
        self.check(f).await?;
        Ok(bin)
    }
}

#[test]
fn owner_keys_generated_histories() {
    use Action::*;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = BTreeSet::new();
    hegel::Hegel::new(|tc| {
        let initial = tc.draw(gs::integers::<u8>().max_value(2));
        let mut steps = vec![StaleTap];
        if initial == 2 {
            steps.extend([
                Stage,
                if tc.draw(gs::booleans()) {
                    Retire
                } else {
                    Revoke
                },
                Issue,
            ]);
        }
        let delay = tc.draw(gs::integers::<u64>().max_value(599999));
        steps.extend([
            Stage,
            Stage,
            Advance(delay),
            Activate,
            Replay,
            Conflict,
            Advance(600000 - delay),
            Activate,
            Issue,
            Retire,
            Stage,
            Advance(600000),
            Issue,
            Activate,
            Retire,
            Advance(330001),
            Retire,
            Revoke,
            Issue,
        ]);
        for _ in 0..tc.draw(gs::integers::<u8>().min_value(2).max_value(12)) {
            steps.push(match tc.draw(gs::integers::<u8>().max_value(8)) {
                0 => Stage,
                1 => Activate,
                2 => Replay,
                3 => Conflict,
                4 => StaleTap,
                5 => Retire,
                6 => Revoke,
                7 => Issue,
                _ => Advance(600000),
            });
        }
        steps.push(BumpFloor);
        runtime.block_on(async {
            let f = fixture(initial).await.unwrap();
            let ports = NativePorts::open(&f).await.unwrap();
            let mut model = Model {
                now: u64::try_from(signed::NOW_SECONDS * 1000).unwrap(),
                ..Default::default()
            };
            if initial == 1 {
                model.genesis = Some("pending_stage".into());
            }
            if initial == 2 {
                let keys = invoke(&f, 0, json!({"operation":"list"})).await.unwrap();
                let id = keys["keys"][0]["kid"].as_str().unwrap().to_owned();
                model.staged = Some((id.clone(), model.now));
                model.lifecycle.insert(id, "staged");
                model.genesis = Some("staged".into());
            }
            model.check(&f).await.unwrap();
            reached.insert(["absent", "pending_stage", "genesis_staged"][usize::from(initial)]);
            for step in steps {
                let before = model.genesis.clone();
                let bin = model.step(&f, &ports, step).await.unwrap();
                reached.insert(bin);
                if before.is_some() && model.genesis.is_none() {
                    reached.insert("genesis_reconciled");
                }
            }
            f.close().await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(32))
    .run();
    eprintln!("Owner keys 32 cases: {reached:?}");
    for bin in [
        "absent",
        "pending_stage",
        "genesis_staged",
        "staged",
        "staged_already_exists",
        "stage_replay",
        "stage_conflict",
        "too_early_activate",
        "activated_with_grace",
        "retire_too_early",
        "retired",
        "revoked",
        "genesis_reconciled",
        "fresh_passkey_refused",
        "reconnect",
        "issued",
        "no_active",
    ] {
        assert!(reached.contains(bin), "unreached {bin}");
    }
}
