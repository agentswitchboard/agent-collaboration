//! The three governance-side writers the Workerd V12 crash cuts hold: how each
//! is arranged, which Durable Object owner its atomic batch commits in, its one
//! command through its production entrance, and the effect it must leave.
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    approval_link_scenarios::ApprovalLinkFixture,
    session_link_scenarios::SESSION_WORKSPACE,
    signin_fixtures::{
        self as signed, Person,
        approval_socket::PersonApprovalEndpoint,
        person_approval_races::{PersonApprovalRaceFixture, propose_owner_decision_for_cli},
    },
};
use fleet_identity_protocol::OrganizationId;
use serde_json::{Value, json};
use workspace_ids::{BotSessionId, WorkLogEntryId, WorkspaceBotId, WorkspaceCollaborationId};
use workspace_model::{
    WorkspaceId,
    workspace_bot_wire::{
        BotHarnessSubmission, WorkspaceBotAnswer, WorkspaceBotCommand, WorkspaceBotOperation,
        WorkspaceBotResult,
    },
    workspace_collaboration_wire::{
        CollaborationCaller, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
        WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
    },
};

use super::super::super::workerd_host::WorkerdHost;
use super::super::fixture::{Fixture, MACHINE_ID, ORGANIZATION};
use super::images::{StoreImages, class_owner, owner};

const PEER_WORKSPACE: &str = "019f0000-0000-7000-8000-0000000c5100";
/// The fixture clock's instant, as the session workspace seed records it.
const PEER_SEEDED_AT: &str = "2030-03-17T17:46:40.000Z";
const REVISIONS: &str = "/internal/organization-authorization-revisions";
const APPROVAL_REQUEST_ROW: &str = "INSERT INTO approval_requests VALUES";
/// The Durable Object classes whose SQLite files own Central and a Workspace.
const CENTRAL_CLASS: &str = "CentralObject";
const WORKSPACE_CLASS: &str = "WorkspaceStoreObject";

/// The governance-side writer under test.
#[derive(Clone, Copy, Debug)]
pub(super) enum WriterFamily {
    /// R45: a Workspace Bot raises an approval with workspace provenance.
    BotRaise,
    /// R46: the peer Workspace accepts a proposed collaboration.
    CollaborationAccept,
    /// R47: the owner records a Session's proposed decision.
    OwnerDecisionRecord,
}

/// The identities the arrangement created.
#[derive(Clone, Debug, Default)]
pub(super) struct Arranged {
    bot_id: Option<WorkspaceBotId>,
    bot_session_id: Option<BotSessionId>,
    collaboration_id: Option<WorkspaceCollaborationId>,
    decision_workspace: Option<WorkspaceId>,
    entry_id: Option<WorkLogEntryId>,
}

/// Fails the case with `message` unless `holds`.
pub(super) fn ensure(holds: bool, message: impl FnOnce() -> String) -> Result<()> {
    if holds { Ok(()) } else { Err(message().into()) }
}

pub(super) fn organization() -> Result<OrganizationId> {
    Ok(ORGANIZATION.to_owned().try_into()?)
}

/// The organization's Central owner file.
pub(super) fn central_owner(images: &StoreImages) -> Result<String> {
    class_owner(images, CENTRAL_CLASS)
}

fn owner_caller() -> Result<CollaborationCaller> {
    Ok(CollaborationCaller::Person {
        person_id: signed::OWNER.parse()?,
    })
}

fn request_id(ordinal: u16) -> Result<workspace_ids::RequestId> {
    Ok(format!("019f0000-0000-7000-8000-0000000c{ordinal:04x}").parse()?)
}

fn approval_requests(images: &StoreImages) -> Result<usize> {
    Ok(owner(images, &central_owner(images)?)?
        .lines()
        .filter(|line| line.starts_with(APPROVAL_REQUEST_ROW))
        .count())
}

impl WriterFamily {
    /// Signed-in link connections one application opens: R47 arrives on a
    /// new Person socket, whose bearer Central admits once.
    pub(super) const fn link_connections_per_apply(self) -> usize {
        match self {
            Self::BotRaise | Self::CollaborationAccept => 0,
            Self::OwnerDecisionRecord => 1,
        }
    }

    /// Only the owner-decision answer carries no minted identity or applying time.
    pub(super) const fn answer_is_exact(self) -> bool {
        matches!(self, Self::OwnerDecisionRecord)
    }

    /// The owner the Worker arms: Central, or the decision's Workspace.
    pub(super) fn armed_owner(self, arranged: &Arranged) -> Result<Value> {
        Ok(match self {
            Self::BotRaise | Self::CollaborationAccept => json!("central"),
            Self::OwnerDecisionRecord => json!({
                "workspace": arranged.decision_workspace.as_ref().ok_or("decision workspace")?
            }),
        })
    }

    /// The owner file whose atomic batch the cut holds.
    pub(super) fn cut_owner(self, images: &StoreImages) -> Result<String> {
        match self {
            Self::BotRaise | Self::CollaborationAccept => central_owner(images),
            Self::OwnerDecisionRecord => class_owner(images, WORKSPACE_CLASS),
        }
    }

    /// Commits the state the writer applies to, through the real link and runtime.
    pub(super) async fn arrange(self, fixture: &Fixture) -> Result<Arranged> {
        let organization = organization()?;
        let runtime = fixture.host.central(&organization).await;
        let home: WorkspaceId = SESSION_WORKSPACE.parse()?;
        match self {
            Self::BotRaise => {
                let registered = runtime
                    .execute_workspace_bot(WorkspaceBotCommand {
                        caller: owner_caller()?,
                        operation: WorkspaceBotOperation::RegisterBot {
                            request_id: request_id(1)?,
                            home_workspaces: vec![home],
                            display_name: "Crash cut bot".to_owned().try_into()?,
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
                    answer: WorkspaceBotAnswer::InternalSessionStarted { session, .. },
                } = started
                else {
                    return Err(format!("bot session: {started:?}").into());
                };
                Ok(Arranged {
                    bot_id: Some(bot.bot_id().clone()),
                    bot_session_id: Some(session.bot_session_id().clone()),
                    ..Arranged::default()
                })
            }
            Self::CollaborationAccept => {
                let seeded = runtime
                    .run_batch(StatementBatch {
                        statements: vec![GuardedStatement {
                            statement: Statement {
                                sql: "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES (?1,'Crash cut peer','active',?2,?2)",
                                args: vec![
                                    SqlValue::Text(PEER_WORKSPACE.to_owned()),
                                    SqlValue::Text(PEER_SEEDED_AT.to_owned()),
                                ],
                            },
                            expect: RowExpectation::Exactly(1),
                        }],
                        alarm: AlarmUpdate::Unchanged,
                    })
                    .await?;
                ensure(matches!(seeded, BatchOutcome::Applied { .. }), || {
                    format!("seeding the peer workspace: {seeded:?}")
                })?;
                let proposed = runtime
                    .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                        caller: owner_caller()?,
                        operation: WorkspaceCollaborationOperation::Propose {
                            request_id: request_id(3)?,
                            proposing_workspace_id: home,
                            peer_workspace_id: PEER_WORKSPACE.parse()?,
                        },
                    })
                    .await?;
                let WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
                } = proposed
                else {
                    return Err(format!("collaboration proposal: {proposed:?}").into());
                };
                Ok(Arranged {
                    collaboration_id: Some(collaboration.collaboration_id().clone()),
                    ..Arranged::default()
                })
            }
            Self::OwnerDecisionRecord => {
                let mut machine = fixture.connect().await?;
                let (workspace, entry_id) = propose_owner_decision_for_cli(
                    &mut machine,
                    &organization,
                    &MACHINE_ID.parse()?,
                )
                .await?;
                drop(machine);
                publish_owner_floors(fixture).await?;
                // The Owner witnesses only inside a workspace they belong to.
                // Its bearer is minted a second earlier so it never shares a
                // once-only bearer identity with a later apply.
                PersonApprovalEndpoint {
                    client: &fixture.client,
                    origin: fixture.host.public_origin(),
                    now_seconds: signed::NOW_SECONDS - 1,
                }
                .connect(&Person::witnessing_owner(
                    ORGANIZATION,
                    signed::NOW_SECONDS - 1,
                )?)
                .await?
                .join_as_owner(ORGANIZATION, workspace.as_str())
                .await?;
                Ok(Arranged {
                    decision_workspace: Some(workspace),
                    entry_id: Some(entry_id),
                    ..Arranged::default()
                })
            }
        }
    }

    /// Applies the writer's one command through its production entrance on
    /// `host`; a retry or replay applies it again.
    pub(super) async fn apply(
        self,
        host: &WorkerdHost,
        client: &reqwest::Client,
        arranged: &Arranged,
    ) -> Result<String> {
        let organization = organization()?;
        match self {
            Self::BotRaise => {
                let raised = host
                    .central(&organization)
                    .await
                    .execute_workspace_bot(WorkspaceBotCommand {
                        caller: owner_caller()?,
                        operation: WorkspaceBotOperation::RaiseBotApproval {
                            request_id: request_id(4)?,
                            bot_id: arranged.bot_id.clone().ok_or("bot")?,
                            bot_session_id: arranged.bot_session_id.clone(),
                            summary: "Crash cut raise".to_owned().try_into()?,
                        },
                    })
                    .await?;
                match &raised {
                    WorkspaceBotResult::Done {
                        answer: WorkspaceBotAnswer::ApprovalRaised { .. },
                    } => Ok(format!("{raised:?}")),
                    other => Err(format!("bot raise answered {other:?}").into()),
                }
            }
            Self::CollaborationAccept => {
                let accepted = host
                    .central(&organization)
                    .await
                    .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                        caller: owner_caller()?,
                        operation: WorkspaceCollaborationOperation::Accept {
                            request_id: request_id(5)?,
                            collaboration_id: arranged
                                .collaboration_id
                                .clone()
                                .ok_or("collaboration")?,
                            accepting_workspace_id: PEER_WORKSPACE.parse()?,
                        },
                    })
                    .await?;
                match &accepted {
                    WorkspaceCollaborationResult::Done {
                        answer: WorkspaceCollaborationAnswer::Accepted { .. },
                    } => Ok(format!("{accepted:?}")),
                    other => Err(format!("collaboration accept answered {other:?}").into()),
                }
            }
            Self::OwnerDecisionRecord => {
                let entry_id = arranged.entry_id.as_ref().ok_or("entry")?;
                let mut person = PersonApprovalEndpoint {
                    client,
                    origin: host.public_origin(),
                    now_seconds: signed::NOW_SECONDS,
                }
                .connect(&Person::witnessing_owner(
                    ORGANIZATION,
                    signed::NOW_SECONDS,
                )?)
                .await?;
                let answer: Value = serde_json::from_slice(
                    &person
                        .call(
                            "recordOwnerDecision",
                            ORGANIZATION,
                            &json!({"kind": "record", "entryId": entry_id}),
                        )
                        .await?
                        .answer()?,
                )?;
                let recorded = json!({"kind": "recorded", "entryId": entry_id});
                ensure(answer == recorded, || {
                    format!("owner decision answered {answer}")
                })?;
                Ok(answer.to_string())
            }
        }
    }

    /// The writer's committed effect in the final images, and nothing in the
    /// approval request table it must not write.
    pub(super) fn check_final_effect(
        self,
        pre: &StoreImages,
        finished: &StoreImages,
        cut_owner: &str,
    ) -> Result<()> {
        let before = approval_requests(pre)?;
        let after = approval_requests(finished)?;
        let central = owner(finished, &central_owner(finished)?)?;
        match self {
            Self::BotRaise => {
                ensure(after == before + 1, || {
                    format!("the bot raise wrote {after} approval requests from {before}")
                })?;
                ensure(
                    central.lines().any(|line| {
                        line.starts_with(APPROVAL_REQUEST_ROW)
                            && line.contains("'workspace_bot',NULL")
                            && line.contains(SESSION_WORKSPACE)
                    }),
                    || "the bot raise must keep its workspace and no machine".to_owned(),
                )
            }
            Self::CollaborationAccept => {
                ensure(after == before, || {
                    format!(
                        "an accepted collaboration wrote approval requests: {before} -> {after}"
                    )
                })?;
                ensure(
                    central.lines().any(|line| {
                        line.starts_with("INSERT INTO workspace_collaborations VALUES")
                            && line.contains("'active'")
                    }),
                    || "the accepted collaboration must be active".to_owned(),
                )
            }
            Self::OwnerDecisionRecord => {
                ensure(after == before, || {
                    format!("an owner decision wrote approval requests: {before} -> {after}")
                })?;
                ensure(
                    owner(finished, cut_owner)?.contains("'decisionOwner'"),
                    || "the recorded decision must be in its Workspace".to_owned(),
                )
            }
        }
    }
}

/// Publishes the organization and owner floors through the private sign-in
/// entrance, so the owner's Person link is admitted.
async fn publish_owner_floors(fixture: &Fixture) -> Result<()> {
    for floor in [
        json!({"kind": "organization", "organizationId": ORGANIZATION, "revision": 3,
               "state": "active", "permissionPolicyDigest": signed::POLICY}),
        json!({"kind": "person", "organizationId": ORGANIZATION, "personId": signed::OWNER,
               "subjectId": signed::OWNER_SUBJECT, "revision": 4, "state": "active"}),
    ] {
        let (status, body) = fixture.post_private(REVISIONS, &floor, Vec::new()).await?;
        ensure(status == 200, || {
            format!(
                "publishing a floor answered {status}: {}",
                String::from_utf8_lossy(&body)
            )
        })?;
    }
    Ok(())
}
