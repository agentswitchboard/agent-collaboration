//! V12 independent state-and-effects oracle for R45–R47 over one Tokio Central.
//!
//! Hegel generates histories over the real production entrances of one
//! organization: machine raises on the machine link (R45 machine provenance),
//! Workspace Bot raises with and without an internal session (R45 bot
//! provenance), collaboration propose/accept/revoke (R46), and the owner's
//! RecordOwnerDecision over the Person link with no fault, an injected
//! Workspace tag-write abort, or a lost first reply (R47). A replay step
//! re-applies the last admitted write with its request identity.
//!
//! A model written only from the requirements (`approval_governance_model`)
//! keeps the expected `approval_requests` provenance, the
//! `workspace_collaborations` pair states and the decision's Workspace effect.
//! After every step independent SQL projections of the owning stores must
//! equal the model. The projection alone cannot see a same-value rewrite, so
//! fixture triggers (`approval_governance_write_witness`) count every write to
//! `approval_requests`, and each collaboration step must add none. Every replay, the aborted decision
//! and every repeated record must leave the owners' whole read-only images
//! unchanged, apart from the signed-in connection's admission row.
use std::cell::{Cell, RefCell};

use central_link_protocol::approval_rpc::RegisterRunReply;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, raise, register_run, require_receipt},
    approval_provider_scenarios::{ProviderAsk, create_bound, provider_raise},
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        self as signed, Person,
        approval_socket::{PersonApprovalEndpoint, SocketApprovalReply},
        person_approval_races::propose_owner_decision_for_cli,
    },
};
use collaboration_central_tokio::test_support::start_session_link_fixture;
use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};
use workspace_ids::{CentralSessionId, WorkLogEntryId, WorkspaceId};
use workspace_model::{
    workspace_bot_wire::{
        BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotCommand, WorkspaceBotOperation,
        WorkspaceBotResult,
    },
    workspace_collaboration_wire::{
        CollaborationCaller, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
        WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
    },
};

use super::super::{
    approval_writer_crash_cut_families::{ensure, publish_owner_floors},
    approval_writer_crash_cut_images::{StoreImages, owner, owner_images, without_link_admissions},
    fixture::signed_clock,
};
use super::NativeApprovalFixture;
use super::approval_governance_model::{Model, Owners, PairState, Provenance};

const PEERS: [&str; 2] = [
    "019f0000-0000-7000-8000-0000000d5101",
    "019f0000-0000-7000-8000-0000000d5102",
];
const SEEDED_AT: &str = "2030-03-17T17:46:40.000Z";
const MAX_STEPS: usize = 9;

#[path = "approval_governance_steps.rs"]
mod steps;
use steps::{RecordFault, Step, draw_step};
#[path = "approval_governance_write_witness.rs"]
mod write_witness;

/// The last admitted write, re-applied by a replay step with its identity.
#[derive(Clone)]
enum Admitted {
    Machine {
        ordinal: u16,
        answer: String,
    },
    Bot {
        operation: WorkspaceBotOperation,
        answer: String,
    },
    Collaboration {
        operation: WorkspaceCollaborationOperation,
        answer: String,
    },
    Record,
}

/// The fixed arrangement every history starts from.
struct Arranged {
    organization: fleet_identity_protocol::OrganizationId,
    machine: String,
    session: CentralSessionId,
    home: WorkspaceId,
    bot_id: workspace_ids::WorkspaceBotId,
    bot_session_id: workspace_ids::BotSessionId,
    decision_workspace: WorkspaceId,
    entry_id: WorkLogEntryId,
}

struct History<'fixture> {
    link: &'fixture NativeApprovalFixture,
    socket: reqwest_websocket::WebSocket,
    arranged: Arranged,
    model: Model,
    next_request: u16,
    last: Option<Admitted>,
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn owner_caller() -> Result<CollaborationCaller> {
    Ok(CollaborationCaller::Person {
        person_id: signed::OWNER.parse()?,
    })
}

fn request_id(ordinal: u16) -> Result<workspace_ids::RequestId> {
    Ok(format!("019f0000-0000-7000-8000-0000000d{ordinal:04x}").parse()?)
}

fn schema(sql: &'static str) -> StatementBatch {
    StatementBatch {
        alarm: AlarmUpdate::Unchanged,
        statements: vec![GuardedStatement {
            statement: Statement { sql, args: vec![] },
            expect: RowExpectation::Any,
        }],
    }
}

fn applied(outcome: BatchOutcome) -> Result<()> {
    ensure(matches!(outcome, BatchOutcome::Applied { .. }), || {
        format!("fixture batch: {outcome:?}")
    })
}

impl<'fixture> History<'fixture> {
    /// A registered run with one bound session, a proposed owner decision with
    /// the owner's floors published, two peer workspaces, and one Workspace
    /// Bot with an active internal session.
    async fn arrange(link: &'fixture NativeApprovalFixture) -> Result<Self> {
        let target = link.target()?;
        let organization = target.organization_id.clone();
        let mut socket = link.connect().await?;
        ensure(
            register_run(&mut socket, &organization, &target.router_run).await?
                == RegisterRunReply::Registered {},
            || "the run was not registered".to_owned(),
        )?;
        let (session, _) = create_bound(&mut socket, &organization, 1, None).await?;
        let (decision_workspace, entry_id) =
            propose_owner_decision_for_cli(&mut socket, &organization, &target.machine_id).await?;
        publish_owner_floors(&link.link.signin_socket).await?;
        // The Owner witnesses only inside a workspace they belong to.
        let client = link.link.client()?;
        let origin = link.link.origin();
        PersonApprovalEndpoint {
            client: &client,
            origin: &origin,
            now_seconds: link.now_seconds(),
        }
        .connect(&Person::witnessing_owner(
            organization.as_str(),
            link.now_seconds(),
        )?)
        .await?
        .join_as_owner(organization.as_str(), decision_workspace.as_str())
        .await?;
        let runtime = link.link.host.central(&organization).await?;
        for peer in PEERS {
            applied(
                runtime
                    .runtime()
                    .statement_host()
                    .run_batch(StatementBatch {
                        statements: vec![GuardedStatement {
                            statement: Statement {
                                sql: "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?1,'Oracle peer '||?1,'active',?2,?2)",
                                args: vec![text(peer), text(SEEDED_AT)],
                            },
                            expect: RowExpectation::Exactly(1),
                        }],
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await?,
            )?;
        }
        write_witness::install(&link.link.host, &organization).await?;
        let home: WorkspaceId = SESSION_WORKSPACE.parse()?;
        let registered = runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner_caller()?,
                operation: WorkspaceBotOperation::RegisterBot {
                    request_id: request_id(1)?,
                    home_workspaces: vec![home.clone()],
                    display_name: "Oracle bot".to_owned().try_into()?,
                    harness_kind: BotHarnessSubmission::PiDurable,
                },
            })
            .await?;
        let WorkspaceBotResult::Done {
            answer: WorkspaceBotAnswer::Registered { bot, .. },
        } = registered
        else {
            return Err(format!("bot registration: {registered:?}").into());
        };
        let started = runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner_caller()?,
                operation: WorkspaceBotOperation::StartInternalSession {
                    request_id: request_id(2)?,
                    bot_id: bot.bot_id().clone(),
                },
            })
            .await?;
        let WorkspaceBotResult::Done {
            answer:
                WorkspaceBotAnswer::InternalSessionStarted {
                    session: started, ..
                },
        } = started
        else {
            return Err(format!("bot session: {started:?}").into());
        };
        Ok(Self {
            link,
            socket,
            arranged: Arranged {
                organization,
                machine: target.machine_id.to_string(),
                session,
                home,
                bot_id: bot.bot_id().clone(),
                bot_session_id: started.bot_session_id().clone(),
                decision_workspace,
                entry_id,
            },
            model: Model::default(),
            next_request: 0x10,
            last: None,
        })
    }

    fn fresh_request(&mut self) -> Result<workspace_ids::RequestId> {
        self.next_request += 1;
        request_id(self.next_request)
    }

    fn images(&self) -> Result<StoreImages> {
        owner_images(self.link.link.root_path())
    }

    async fn check(&self, stage: &str) -> Result<()> {
        self.model
            .check(
                &Owners {
                    host: &self.link.link.host,
                    organization: &self.arranged.organization,
                    home: &self.arranged.home,
                    decision_workspace: &self.arranged.decision_workspace,
                    entry_id: &self.arranged.entry_id,
                },
                stage,
            )
            .await
    }

    async fn apply(&mut self, step: Step) -> Result<()> {
        match step {
            Step::MachineRaise => {
                self.next_request += 1;
                let ordinal = self.next_request;
                let answer = self.raise_machine(ordinal).await?;
                self.model.approvals.push(Provenance {
                    origin: "machine_session".to_owned(),
                    machine: Some(self.arranged.machine.clone()),
                    workspace: SESSION_WORKSPACE.to_owned(),
                    bot: None,
                    bot_session: None,
                });
                self.last = Some(Admitted::Machine { ordinal, answer });
            }
            Step::BotRaise { bound } => {
                let operation = WorkspaceBotOperation::RaiseBotApproval {
                    request_id: self.fresh_request()?,
                    bot_id: self.arranged.bot_id.clone(),
                    bot_session_id: bound.then(|| self.arranged.bot_session_id.clone()),
                    summary: "Oracle bot raise".to_owned().try_into()?,
                };
                let answer = self.bot(operation.clone()).await?;
                self.model.approvals.push(Provenance {
                    origin: "workspace_bot".to_owned(),
                    machine: None,
                    workspace: SESSION_WORKSPACE.to_owned(),
                    bot: Some(self.arranged.bot_id.to_string()),
                    bot_session: bound.then(|| self.arranged.bot_session_id.to_string()),
                });
                self.last = Some(Admitted::Bot { operation, answer });
            }
            Step::Collaborate { peer } => self.advance_pair(peer).await?,
            Step::Record(fault) => self.record(fault).await?,
            Step::Replay => self.replay().await?,
        }
        Ok(())
    }

    /// Proposes (by home), accepts (by the peer) or revokes (by home) the
    /// pair with `PEERS[index]`; a revoked pair stays revoked.
    async fn advance_pair(&mut self, index: usize) -> Result<()> {
        let peer = *PEERS.get(index).ok_or("peer index")?;
        let request_id = self.fresh_request()?;
        let (operation, next, known_id) = match self.model.pairs.get(peer) {
            None => (
                WorkspaceCollaborationOperation::Propose {
                    request_id,
                    proposing_workspace_id: self.arranged.home.clone(),
                    peer_workspace_id: peer.parse()?,
                },
                PairState::Proposed,
                None,
            ),
            Some((id, PairState::Proposed)) => (
                WorkspaceCollaborationOperation::Accept {
                    request_id,
                    collaboration_id: id.parse()?,
                    accepting_workspace_id: peer.parse()?,
                },
                PairState::Active,
                Some(id.clone()),
            ),
            Some((id, PairState::Active)) => (
                WorkspaceCollaborationOperation::Revoke {
                    request_id,
                    collaboration_id: id.parse()?,
                    revoking_workspace_id: self.arranged.home.clone(),
                },
                PairState::Revoked,
                Some(id.clone()),
            ),
            Some((_, PairState::Revoked)) => return Ok(()),
        };
        let host = &self.link.link.host;
        let writes_before = write_witness::writes(host, &self.arranged.organization).await?;
        let (answer, id) = self.collaborate(operation.clone()).await?;
        let written =
            write_witness::writes(host, &self.arranged.organization).await? - writes_before;
        ensure(written == 0, || {
            format!("a collaboration step wrote approval_requests {written} times")
        })?;
        ensure(known_id.as_ref().is_none_or(|known| *known == id), || {
            format!("the collaboration with {peer} changed identity to {id}")
        })?;
        self.model.pairs.insert(peer, (id, next));
        self.last = Some(Admitted::Collaboration { operation, answer });
        Ok(())
    }

    async fn raise_machine(&mut self, ordinal: u16) -> Result<String> {
        let target = self.link.target()?;
        let request = provider_raise(
            &target,
            &self.arranged.session,
            ordinal,
            ProviderAsk::Approval,
        )?;
        let receipt =
            require_receipt(raise(&mut self.socket, &self.arranged.organization, request).await?)?;
        Ok(format!("{receipt:?}"))
    }

    async fn bot(&self, operation: WorkspaceBotOperation) -> Result<String> {
        let runtime = self
            .link
            .link
            .host
            .central(&self.arranged.organization)
            .await?;
        let answer = runtime
            .execute_workspace_bot(WorkspaceBotCommand {
                caller: owner_caller()?,
                operation,
            })
            .await?;
        ensure(
            matches!(
                answer,
                WorkspaceBotResult::Done {
                    answer: WorkspaceBotAnswer::ApprovalRaised { .. }
                }
            ),
            || format!("bot raise answered {answer:?}"),
        )?;
        Ok(format!("{answer:?}"))
    }

    async fn collaborate(
        &self,
        operation: WorkspaceCollaborationOperation,
    ) -> Result<(String, String)> {
        let runtime = self
            .link
            .link
            .host
            .central(&self.arranged.organization)
            .await?;
        let answer = runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner_caller()?,
                operation,
            })
            .await?;
        let id = match &answer {
            WorkspaceCollaborationResult::Done {
                answer:
                    WorkspaceCollaborationAnswer::Proposed { collaboration, .. }
                    | WorkspaceCollaborationAnswer::Accepted { collaboration, .. }
                    | WorkspaceCollaborationAnswer::Revoked { collaboration, .. },
            } => collaboration.collaboration_id().to_string(),
            other => return Err(format!("collaboration answered {other:?}").into()),
        };
        Ok((format!("{answer:?}"), id))
    }

    /// One new Person socket and one record call; a transport failure is kept
    /// as the inner error so a lost reply can be told apart.
    async fn record_once(&self) -> Result<std::result::Result<SocketApprovalReply, String>> {
        let client = self.link.link.client()?;
        let origin = self.link.link.origin();
        let now = self.link.now_seconds();
        let mut person = PersonApprovalEndpoint {
            client: &client,
            origin: &origin,
            now_seconds: now,
        }
        .connect(&Person::witnessing_owner(
            self.arranged.organization.as_str(),
            now,
        )?)
        .await?;
        Ok(person
            .call(
                "recordOwnerDecision",
                self.arranged.organization.as_str(),
                &json!({"kind": "record", "entryId": self.arranged.entry_id}),
            )
            .await
            .map_err(|error| error.to_string()))
    }

    async fn record_recorded(&self) -> Result<()> {
        let reply = self.record_once().await??;
        let answer: Value = serde_json::from_slice(&reply.answer()?)?;
        let recorded = json!({"kind": "recorded", "entryId": self.arranged.entry_id});
        ensure(answer == recorded, || format!("record answered {answer}"))
    }

    async fn record(&mut self, fault: RecordFault) -> Result<()> {
        if self.model.decision_recorded {
            // A repeated record replays the recorded outcome with no effect.
            let before = without_link_admissions(&self.images()?);
            self.record_recorded().await?;
            let after = without_link_admissions(&self.images()?);
            return ensure(before == after, || "a repeated record wrote".to_owned());
        }
        let runtime = self
            .link
            .link
            .host
            .central(&self.arranged.organization)
            .await?;
        let fleet = runtime.runtime();
        match fault {
            RecordFault::None => {
                self.record_recorded().await?;
                self.model.decision_recorded = true;
                self.last = Some(Admitted::Record);
            }
            RecordFault::TagAbort => {
                let workspace = &self.arranged.decision_workspace;
                applied(fleet.batch_workspace(workspace, schema("CREATE TRIGGER oracle_reject_owner_decision_tag BEFORE INSERT ON workspace_work_log_tags BEGIN SELECT RAISE(ABORT,'oracle owner-decision tag failure'); END")).await?)?;
                let owner_file = format!("workspace-stores/{workspace}.sqlite");
                let before = self.images()?;
                let reply = self.record_once().await??;
                let refused = match &reply {
                    SocketApprovalReply::Answer(raw) => {
                        serde_json::from_slice::<Value>(raw)?
                            .get("kind")
                            .and_then(Value::as_str)
                            == Some("conflict")
                    }
                    SocketApprovalReply::Refused { reason } => reason == "centralFault",
                    SocketApprovalReply::Closed { .. } => false,
                };
                ensure(refused, || format!("a tag-write abort answered {reply:?}"))?;
                let after = self.images()?;
                ensure(
                    owner(&before, &owner_file)? == owner(&after, &owner_file)?,
                    || "the aborted owner decision wrote its Workspace".to_owned(),
                )?;
                applied(
                    fleet
                        .batch_workspace(
                            workspace,
                            schema("DROP TRIGGER oracle_reject_owner_decision_tag"),
                        )
                        .await?,
                )?;
            }
            RecordFault::ReplyLoss => {
                fleet.lose_reply_after_apply(self.arranged.entry_id.as_str().parse()?);
                if let Ok(reply) = self.record_once().await? {
                    ensure(matches!(reply, SocketApprovalReply::Closed { .. }), || {
                        format!("a lost first reply still answered {reply:?}")
                    })?;
                }
                self.model.decision_recorded = true;
                self.last = Some(Admitted::Record);
            }
        }
        Ok(())
    }

    async fn replay(&mut self) -> Result<()> {
        let Some(last) = self.last.clone() else {
            return Ok(());
        };
        let before = without_link_admissions(&self.images()?);
        match last {
            Admitted::Machine { ordinal, answer } => {
                let again = self.raise_machine(ordinal).await?;
                ensure(again == answer, || {
                    format!("machine replay answered {again}, first {answer}")
                })?;
            }
            Admitted::Bot { operation, answer } => {
                let again = self.bot(operation).await?;
                ensure(again == answer, || {
                    format!("bot replay answered {again}, first {answer}")
                })?;
            }
            Admitted::Collaboration { operation, answer } => {
                let (again, _) = self.collaborate(operation).await?;
                ensure(again == answer, || {
                    format!("collaboration replay answered {again}, first {answer}")
                })?;
            }
            Admitted::Record => self.record_recorded().await?,
        }
        let after = without_link_admissions(&self.images()?);
        ensure(before == after, || "a replay wrote".to_owned())
    }
}

async fn run_history(steps: Vec<Step>) -> Result<()> {
    let link = NativeApprovalFixture {
        link: start_session_link_fixture(signed_clock()?).await?,
        before_alarm: Cell::new(0),
        delivery_answer: RefCell::default(),
        before_write: RefCell::default(),
        notice_recovery: RefCell::default(),
    };
    let observed = async {
        let mut history = History::arrange(&link).await?;
        history.check("after the arrangement").await?;
        for (index, step) in steps.into_iter().enumerate() {
            history.apply(step).await?;
            history
                .check(&format!("after step {} ({step:?})", index + 1))
                .await?;
        }
        Ok(())
    }
    .await;
    link.link.close().await?;
    observed
}

#[hegel::test(test_cases = 60, seed = Some(20261205), suppress_health_check = [hegel::HealthCheck::TooSlow])]
fn generated_governance_histories_keep_provenance_pairs_and_decisions_exact(tc: TestCase) {
    let length = tc.draw(gs::integers::<usize>().min_value(1).max_value(MAX_STEPS));
    let steps: Vec<Step> = (0..length).map(|_| draw_step(&tc)).collect();
    let outcome = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime")
        .block_on(run_history(steps.clone()));
    if let Err(error) = outcome {
        panic!("history {steps:?} broke the oracle: {error}");
    }
    println!("oracle history held: {steps:?}");
}
