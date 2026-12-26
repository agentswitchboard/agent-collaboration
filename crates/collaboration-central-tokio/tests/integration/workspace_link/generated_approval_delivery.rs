//! Real holder socket, real host transactions, independently recorded decisions.
use super::{
    ApprovalLinkFixture, LedgerFixture, MacDeliveryEvent, NativeApprovalFixture, Result,
    hold_other_renewal, ledger_fixture,
};
use central_link_protocol::{
    CorrelationId, MacCallKind,
    approval_rpc::{ApprovalHolderTarget, DeliverEndingReply, RaiseApprovalRpc, RegisterRunReply},
};
use central_storage::SqlValue;
use collaboration_central_conformance::{
    approval_link_scenarios::{
        announce_mac_calls, answer_ending, heartbeat, next_ending, raise, read_request,
        receive_frame, register_run, require_receipt, seeded_decided,
    },
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    parent_approval_scenarios::missed_ending_offer_scenarios::{registered_socket, renew_holder},
};
use fleet_rpc::Rpc;
use hegel::{Hegel, Settings, TestCase, generators as gs};
use reqwest_websocket::{CloseCode, WebSocket};
use std::collections::{BTreeMap, BTreeSet};
use workspace_ids::{ApprovalRequestId, CentralSessionId, PersonId};

type Counts = BTreeMap<&'static str, usize>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Received,
    Rollback,
    LostCommit,
    NotReady,
    StopOwed,
    Silent,
    Late,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Decide { held: bool, answer: Reply },
    Renew(Reply),
    Reconnect(Reply),
    Second(Reply),
    Drain,
}

struct Decision {
    request: <RaiseApprovalRpc as Rpc>::Request,
    person: PersonId,
    received: bool,
}

struct Script<'a> {
    fixture: &'a NativeApprovalFixture,
    target: ApprovalHolderTarget,
    session: CentralSessionId,
    socket: WebSocket,
    decisions: BTreeMap<ApprovalRequestId, Decision>,
    retry: BTreeSet<ApprovalRequestId>,
    late: BTreeMap<ApprovalRequestId, CorrelationId>,
    completed: u64,
}

const AFTER: MacDeliveryEvent = MacDeliveryEvent::AfterEndingOffer;

impl<'a> Script<'a> {
    async fn start(fixture: &'a NativeApprovalFixture) -> Result<Self> {
        let target = fixture.target()?;
        let mut socket = registered_socket(fixture, &target).await?;
        let (session, _) = create_bound(&mut socket, &target.organization_id, 102, None).await?;
        Ok(Self {
            fixture,
            target,
            session,
            socket,
            decisions: BTreeMap::new(),
            retry: BTreeSet::new(),
            late: BTreeMap::new(),
            completed: fixture.mac_event_count(AFTER).await?,
        })
    }

    async fn decide(&mut self, held: bool) -> Result<ApprovalRequestId> {
        let ordinal = u16::try_from(self.decisions.len())?;
        let request = provider_raise(
            &self.target,
            &self.session,
            710 + ordinal,
            ProviderAsk::Approval,
        )?;
        require_receipt(
            raise(
                &mut self.socket,
                &self.target.organization_id,
                request.clone(),
            )
            .await?,
        )?;
        let id = request.request_id().clone();
        let mut decision = super::super::fixture_decision(&id)?;
        decision.operation_id = format!("019f0000-0000-7000-8000-000000a1{ordinal:04x}").parse()?;
        decision.person_id = format!("019f0000-0000-7000-8000-000000a2{ordinal:04x}").parse()?;
        let person = decision.person_id.clone();
        let point = MacDeliveryEvent::BeforeEndingSocketWrite;
        if held {
            self.fixture.hold_mac_event(point).await?;
        }
        self.fixture
            .link
            .host
            .fixture_decide_approval(&self.target.organization_id, decision)
            .await?;
        if held {
            self.fixture.wait_mac_event_hold(point).await?;
            hold_other_renewal(self.fixture, async || Ok(())).await?;
        }
        assert!(
            self.decisions
                .insert(
                    id.clone(),
                    Decision {
                        request,
                        person,
                        received: false
                    }
                )
                .is_none()
        );
        Ok(id)
    }

    fn owed(&self) -> BTreeSet<ApprovalRequestId> {
        self.decisions
            .iter()
            .filter(|(_, d)| !d.received)
            .map(|(id, _)| id.clone())
            .collect()
    }

    async fn reconnect(mut self) -> Result<Self> {
        self.socket.close(CloseCode::Normal, None).await?;
        self.socket = self.fixture.connect_without_capabilities().await?;
        announce_mac_calls(&mut self.socket, vec![MacCallKind::DeliverEnding]).await?;
        assert_eq!(
            register_run(
                &mut self.socket,
                &self.target.organization_id,
                &self.target.router_run
            )
            .await?,
            RegisterRunReply::Registered {}
        );
        Ok(self)
    }

    async fn check_store(&self) -> Result<()> {
        for (id, d) in &self.decisions {
            let expected = if d.received {
                "received_by_holder"
            } else {
                "owed"
            };
            assert_eq!(
                read_request(self.fixture, &d.request).await?,
                [
                    SqlValue::Text("ended".into()),
                    SqlValue::Text(expected.into())
                ],
                "{id:?}"
            );
        }
        Ok(())
    }

    async fn complete(&mut self, count: u64) -> Result<()> {
        self.completed += count;
        tokio::select! {
            result=self.fixture.wait_mac_event_count(AFTER,self.completed)=>result?,
            unexpected=receive_frame(&mut self.socket)=>return Err(format!("overlapping offer: {:?}",unexpected?).into()),
        }
        Ok(())
    }

    async fn receive_wave(
        &mut self,
        mut expected: BTreeSet<ApprovalRequestId>,
    ) -> Result<BTreeMap<ApprovalRequestId, CorrelationId>> {
        let mut open = BTreeMap::new();
        while !expected.is_empty() {
            // An offer cannot have completed before the Mac answers or time advances.
            // In particular the original bug finishes the held offer with no frame.
            let (correlation, offer) = tokio::select! {
                frame=next_ending(&mut self.socket,&self.target)=>frame?,
                result=self.fixture.wait_mac_event_count(AFTER,self.completed+1)=>{
                    result?;
                    return Err(format!("attempt completed before the expected frame: {expected:?}").into());
                }
            };
            let id = offer.request_id().clone();
            assert!(
                expected.remove(&id),
                "duplicate, previously saved or unrequested offer: {id:?}"
            );
            let d = self.decisions.get(&id).ok_or("no decision")?;
            assert!(!d.received);
            assert_eq!(offer.contents_digest(), &d.request.contents_digest()?);
            assert_eq!(offer.into_ending(), seeded_decided(d.person.clone())?);
            assert!(open.insert(id, correlation).is_none());
        }
        // A Ping orders any duplicate already queued behind the last first offer.
        heartbeat(&mut self.socket).await?;
        for (id, old) in std::mem::take(&mut self.late) {
            assert_ne!(open.get(&id), Some(&old));
            answer_ending(
                &mut self.socket,
                self.target.clone(),
                old,
                DeliverEndingReply::Received {},
            )
            .await?;
            heartbeat(&mut self.socket).await?;
            self.check_store().await?;
        }
        Ok(open)
    }

    async fn answer(
        &mut self,
        id: ApprovalRequestId,
        correlation: CorrelationId,
        reply: Reply,
        counts: &mut Counts,
    ) -> Result<()> {
        let runtime = self
            .fixture
            .link
            .host
            .central(&self.target.organization_id)
            .await?;
        let store = runtime.runtime().statement_host();
        let probe = store.approval_write_probe();
        let (wire, label) = match reply {
            Reply::Rollback => {
                probe.arm(None);
                self.fixture.fail_next_applying_write().await?;
                (DeliverEndingReply::Received {}, "save rollback")
            }
            Reply::LostCommit => {
                probe.lose_next_commit_reply();
                (DeliverEndingReply::Received {}, "lost confirmation")
            }
            Reply::Received => (DeliverEndingReply::Received {}, "received"),
            Reply::NotReady => (DeliverEndingReply::HolderNotReady {}, "not ready"),
            Reply::StopOwed => (DeliverEndingReply::StopOwed {}, "stop owed"),
            Reply::Silent | Reply::Late => {
                return Err("silent offer should have no immediate reply".into());
            }
        };
        answer_ending(&mut self.socket, self.target.clone(), correlation, wire).await?;
        self.complete(1).await?;
        match reply {
            Reply::LostCommit => assert!(
                probe.trace().is_some_and(|writes| writes.is_empty()),
                "no reconciliation read"
            ),
            Reply::Rollback => assert!(
                probe.trace().is_some_and(|writes| !writes.is_empty()),
                "no applying write"
            ),
            Reply::Received | Reply::NotReady | Reply::StopOwed | Reply::Silent | Reply::Late => {}
        }
        if matches!(wire, DeliverEndingReply::Received {}) {
            self.decisions
                .get_mut(&id)
                .ok_or("no decided request")?
                .received = true;
        }
        *counts.entry(label).or_default() += 1;
        Ok(())
    }

    async fn wave(
        &mut self,
        expected: BTreeSet<ApprovalRequestId>,
        reply: Reply,
        second: bool,
        counts: &mut Counts,
    ) -> Result<()> {
        let open = self.receive_wave(expected).await?;
        if !second && matches!(reply, Reply::NotReady | Reply::Silent | Reply::Late) {
            self.retry.extend(open.keys().cloned());
        }
        if matches!(reply, Reply::Silent | Reply::Late) && !open.is_empty() {
            self.fixture.advance(5).await?;
            self.complete(u64::try_from(open.len())?).await?;
            *counts.entry("silent").or_default() += open.len();
            if reply == Reply::Late {
                self.late = open;
            }
        } else {
            for (id, correlation) in open {
                self.answer(id, correlation, reply, counts).await?;
            }
        }
        self.check_store().await?;
        heartbeat(&mut self.socket).await?;
        Ok(())
    }

    async fn run(mut self, steps: &[Step], counts: &mut Counts) -> Result<()> {
        for &step in steps {
            let (expected, reply, label) = match step {
                Step::Decide { held, answer } => {
                    let id = self.decide(held).await?;
                    if held {
                        *counts.entry("held turn").or_default() += 1;
                    }
                    (BTreeSet::from([id]), answer, "raise and decide")
                }
                Step::Second(answer) => {
                    self.fixture.advance(1).await?;
                    (std::mem::take(&mut self.retry), answer, "one second")
                }
                Step::Reconnect(answer) => {
                    self = self.reconnect().await?;
                    (self.owed(), answer, "reconnect")
                }
                Step::Renew(_) | Step::Drain => {
                    renew_holder(self.fixture, &mut self.socket).await?;
                    if let Step::Renew(answer) = step {
                        (self.owed(), answer, "renew")
                    } else {
                        (self.owed(), Reply::Received, "final renewal")
                    }
                }
            };
            let late = self.late.len();
            self.wave(expected, reply, matches!(step, Step::Second(_)), counts)
                .await?;
            if late > 0 {
                *counts.entry("late answer").or_default() += late;
            }
            *counts.entry(label).or_default() += 1;
        }
        assert!(self.owed().is_empty() && self.retry.is_empty() && self.late.is_empty());
        self.check_store().await?;
        self.socket.close(CloseCode::Normal, None).await?;
        Ok(())
    }
}

fn script(case: &TestCase) -> Vec<Step> {
    use Reply::{Late, LostCommit, NotReady, Received, Rollback, Silent, StopOwed};
    let mut steps = vec![];
    let requests = case.draw(gs::integers::<u8>().min_value(2).max_value(4));
    let events = case.draw(gs::integers::<u8>().min_value(2).max_value(4));
    let mut remaining = requests;
    let mut links = events;
    for i in 0..requests + events {
        let reply = case.draw(gs::sampled_from(vec![
            Late, Silent, NotReady, StopOwed, Received, LostCommit, Rollback,
        ]));
        let next = if i == 0 || links == 0 || (remaining != 0 && case.draw(gs::booleans())) {
            remaining -= 1;
            Step::Decide {
                held: i == 0,
                answer: reply,
            }
        } else if case.draw(gs::booleans()) {
            links -= 1;
            Step::Renew(reply)
        } else {
            links -= 1;
            Step::Reconnect(reply)
        };
        let retry = matches!(reply, Late | Silent | NotReady);
        if steps.len() + 1 + usize::from(retry) > 11 {
            break;
        }
        steps.push(next);
        if retry {
            steps.push(Step::Second(case.draw(gs::sampled_from(vec![
                StopOwed, NotReady, Silent, Received, LostCommit, Rollback,
            ]))));
        }
    }
    steps.push(Step::Drain);
    steps
}

async fn exercise(steps: &[Step], counts: &mut Counts) -> Result<()> {
    let fixture = ledger_fixture().await?;
    let observed = async { Script::start(&fixture).await?.run(steps, counts).await }.await;
    fixture.link.close().await?;
    observed
}

#[test]
fn scripted_socket_faults_drain_every_decided_request() {
    use Reply::{Late, LostCommit, NotReady, Rollback, StopOwed};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let steps = [
        Step::Decide {
            held: true,
            answer: Late,
        },
        Step::Second(StopOwed),
        Step::Decide {
            held: false,
            answer: Rollback,
        },
        Step::Decide {
            held: false,
            answer: LostCommit,
        },
        Step::Renew(NotReady),
        Step::Second(StopOwed),
        Step::Reconnect(StopOwed),
        Step::Drain,
    ];
    let mut counts = Counts::new();
    let result = runtime.block_on(exercise(&steps, &mut counts));
    assert!(result.is_ok(), "{steps:?}: {result:?}");
}

#[test]
fn generated_socket_faults_drain_every_decided_request() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut counts = Counts::new();
    let mut generated = 0;
    let mut run = |steps: &[Step]| {
        let result = runtime.block_on(exercise(steps, &mut counts));
        assert!(result.is_ok(), "{steps:?}: {result:?}");
    };
    Hegel::new(|case| {
        let steps = script(&case);
        case.note(&format!("{steps:?}"));
        run(&steps);
        generated += 1;
    })
    .settings(Settings::new().test_cases(19).seed(Some(4804)))
    .run();
    eprintln!("socket delivery {generated} generated histories, {counts:?}");
    assert!(generated > 0);
    for label in [
        "raise and decide",
        "held turn",
        "silent",
        "late answer",
        "one second",
        "stop owed",
        "not ready",
        "received",
        "save rollback",
        "lost confirmation",
        "renew",
        "reconnect",
        "final renewal",
    ] {
        assert!(counts.contains_key(label), "unreached: {label}");
    }
}
