//! Drive the Session proposal and Person decision through both live sockets.

#[path = "owner_decision_race.rs"]
mod owner_decision_race;
pub use owner_decision_race::OwnerDecisionRaceStep;
#[path = "owner_decision_removal.rs"]
mod owner_decision_removal;

use central_link_protocol::{
    CentralLinkRpc, DataFrame, LinkCallRefusal, LinkFrame, ReplyPayload, RequestScope,
    RequestStatusAnswer, RequestStatusQuery, TypedCallResult,
    owner_decision_rpc::{OwnerDecisionRequest, RecordOwnerDecisionRpc},
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_rpc::Envelope;
use serde_json::{Value, json};
use workspace_ids::{WorkLogEntryId, WorkspaceId};
use workspace_model::{
    Caller, ItemRef, RefusalReason, WorkLogCategory, WorkspaceAnswer, WorkspaceOperation as Op,
    WorkspaceResult, owner_decision::OwnerDecisionDraft,
};

use super::{Person, PersonApprovalRaceFixture, REVISIONS, expect_ok, publish_person_floors};
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, send_frame},
    machine_link_boundary::mail_fixture_correlation,
    session_actor_history_scenario::workspace_call,
    session_admission_scenarios::{bind, receive_request_answer},
    signin_fixtures::approval_socket::SocketApprovalReply,
};

const CALL: &str = "recordOwnerDecision";

pub async fn check_record_owner_decision(
    fixture: &impl PersonApprovalRaceFixture,
    read_workspace: impl AsyncFn(
        &WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
    write_workspace: impl AsyncFn(
        &WorkspaceId,
        StatementBatch,
    ) -> std::result::Result<BatchOutcome, StoreFailure>,
    lose_reply: impl AsyncFn(&WorkLogEntryId) -> Result<()>,
    control_workspace: impl AsyncFn(&WorkspaceId, OwnerDecisionRaceStep) -> Result<()>,
) -> Result<()> {
    let link = fixture.link();
    let target = link.target()?;
    let organization = &target.organization_id;
    let mut machine = link.connect().await?;
    let session = bind(
        &mut machine,
        organization,
        &target.machine_id,
        "decision-proposer",
    )
    .await?;
    let workspace: WorkspaceId = crate::session_link_scenarios::SESSION_WORKSPACE.parse()?;
    let project_id = create_decision_project(&mut machine, &session, &workspace).await?;
    let body = "Adopt the revised decision".to_owned().try_into()?;
    let denied = workspace_call(
        &mut machine,
        0x7e03,
        &session,
        &workspace,
        Op::WorkLogAdd {
            project_id: project_id.clone(),
            body,
            tags: vec![],
            category: WorkLogCategory::DecisionOwner,
            supersedes: None,
            deliverable_id: None,
        },
    )
    .await?;
    assert_eq!(
        denied.result,
        WorkspaceResult::Refused(RefusalReason::OwnerDecisionNeedsPerson)
    );
    let previous = workspace_call(
        &mut machine,
        0x7e04,
        &session,
        &workspace,
        Op::WorkLogAdd {
            project_id: project_id.clone(),
            body: "An earlier agent decision".to_owned().try_into()?,
            tags: vec![],
            category: WorkLogCategory::DecisionAgent,
            supersedes: None,
            deliverable_id: None,
        },
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::WorkLogEntry(predecessor),
        ..
    }) = previous.result
    else {
        return Err("could not create predecessor".into());
    };
    let draft = OwnerDecisionDraft {
        project_id,
        body: "Adopt the revised decision".to_owned().try_into()?,
        tags: vec!["decision".to_owned().try_into()?],
        supersedes: Some(predecessor.clone()),
        deliverable_id: None,
    };
    let propose = Op::ProposeOwnerDecision {
        draft: draft.clone(),
    };
    let proposal =
        workspace_call(&mut machine, 0x7e05, &session, &workspace, propose.clone()).await?;
    let WorkspaceResult::Done(WorkspaceAnswer::OwnerDecisionProposed { entry_id }) =
        &proposal.result
    else {
        return Err("the admitted Session did not receive a proposal identity".into());
    };
    let repeated = workspace_call(&mut machine, 0x7e05, &session, &workspace, propose).await?;
    assert_eq!(proposal, repeated);
    let status_correlation = mail_fixture_correlation(0x7e57)?;
    send_frame(
        &mut machine,
        LinkFrame::Data(DataFrame::RequestStatus {
            correlation_id: status_correlation.clone(),
            caller: Caller::Session(session.0.clone()),
            session_proof: Some(session.1.clone()),
            query: RequestStatusQuery {
                request_id: String::from(mail_fixture_correlation(0x7e05)?).parse()?,
                scope: RequestScope::Workspace(workspace.clone()),
            },
        }),
    )
    .await?;
    let DataFrame::RequestStatusReply {
        correlation_id,
        result,
    } = receive_request_answer(&mut machine).await?
    else {
        return Err("expected original proposal request status".into());
    };
    assert_eq!(correlation_id, status_correlation);
    assert_eq!(
        *result,
        RequestStatusAnswer::Answered(ReplyPayload::Workspace(proposal.clone()))
    );
    let different = workspace_call(
        &mut machine,
        0x7e05,
        &session,
        &workspace,
        Op::ProposeOwnerDecision {
            draft: OwnerDecisionDraft {
                body: "Different draft".to_owned().try_into()?,
                ..draft.clone()
            },
        },
    )
    .await?;
    assert_eq!(
        different.result,
        WorkspaceResult::Refused(RefusalReason::RequestIdReused)
    );
    let duplicate_workspace_write = workspace_call(
        &mut machine,
        0x7e05,
        &session,
        &workspace,
        Op::WorkLogAdd {
            project_id: draft.project_id.clone(),
            body: draft.body.clone(),
            tags: vec![],
            category: WorkLogCategory::Log,
            supersedes: None,
            deliverable_id: None,
        },
    )
    .await?;
    assert_eq!(
        duplicate_workspace_write.result,
        WorkspaceResult::Refused(RefusalReason::RequestIdReused)
    );

    let correlation = mail_fixture_correlation(0x7e06)?;
    send_frame(
        &mut machine,
        LinkFrame::Data(DataFrame::CallCentral {
            correlation_id: correlation.clone(),
            request: Box::new(RecordOwnerDecisionRpc::request(Envelope {
                target: organization.clone(),
                body: OwnerDecisionRequest::Record {
                    entry_id: entry_id.clone(),
                },
            })),
        }),
    )
    .await?;
    let frame = receive_request_answer(&mut machine).await?;
    assert!(
        matches!(frame, DataFrame::CentralCallReply { correlation_id, result }
        if correlation_id == correlation && matches!(*result, TypedCallResult::Refused { reason: LinkCallRefusal::NotPermitted }))
    );

    publish_person_floors(fixture, organization.as_str()).await?;
    let owner = Person::witnessing_owner(organization.as_str(), link.now_seconds())?;
    let mut person = fixture.connect_person(&owner).await?;
    let record = json!({"kind":"record","entryId":entry_id});
    let read = json!({"kind":"read","entryId":entry_id});
    // The machine needed its owner at registration. Isolate the later nonmember read.
    link.fixture_write(Statement {
        sql: "DELETE FROM workspace_members WHERE workspace_id=?1 AND person_id=?2",
        args: vec![text(&workspace), text(&owner.id)],
    })
    .await?;
    // Until the Owner is a member, the proposal answers exactly like a
    // missing one, on read and record alike (DA-R10).
    let missing_entry = crate::signin_fixtures::fresh_request_id(link.now_seconds())?;
    for kind in ["read", "record"] {
        let hidden = person
            .call(
                CALL,
                organization.as_str(),
                &json!({"kind":kind,"entryId":entry_id}),
            )
            .await?;
        let missing = person
            .call(
                CALL,
                organization.as_str(),
                &json!({"kind":kind,"entryId":missing_entry}),
            )
            .await?;
        assert_eq!(answer(hidden.clone())?, json!({"kind":"notFound"}));
        assert_eq!(hidden.answer()?, missing.answer()?);
    }
    person
        .join_as_owner(organization.as_str(), workspace.as_str())
        .await?;
    let pending = json!({"kind":"pending","proposal":{"entryId":entry_id,"workspaceId":workspace,"draft":draft}});
    assert_eq!(
        answer(person.call(CALL, organization.as_str(), &read).await?)?,
        pending
    );
    let state = || {
        Statement {
        sql: "SELECT category,body,author,status,superseded_by_entry_id FROM workspace_work_log_entries
              WHERE entry_id=?1 OR entry_id=?2 ORDER BY category",
        args: vec![text(entry_id), text(&predecessor)],
    }
    };
    let before = read_workspace(&workspace, state()).await?.rows;
    assert_eq!(before.len(), 1);
    let original_proposal = link.read(proposal_state(entry_id)).await?.rows;
    assert_eq!(original_proposal.len(), 1);

    assert!(matches!(write_workspace(&workspace, schema("CREATE TRIGGER reject_owner_decision_tag BEFORE INSERT ON workspace_work_log_tags BEGIN SELECT RAISE(ABORT,'fixture owner-decision tag failure'); END")).await?, BatchOutcome::Applied { .. }));
    let forced_failure = person.call(CALL, organization.as_str(), &record).await?;
    match forced_failure {
        SocketApprovalReply::Answer(raw) => {
            let reply: Value = serde_json::from_slice(&raw)?;
            assert_eq!(reply.get("kind").and_then(Value::as_str), Some("conflict"));
        }
        SocketApprovalReply::Refused { reason } => assert_eq!(reason, "centralFault"),
        SocketApprovalReply::Closed { code } => {
            return Err(format!("rollback unexpectedly closed Person socket: {code}").into());
        }
    }
    assert_eq!(read_workspace(&workspace, state()).await?.rows, before);
    assert_eq!(
        link.read(proposal_state(entry_id)).await?.rows,
        original_proposal
    );
    assert_eq!(
        answer(person.call(CALL, organization.as_str(), &read).await?)?,
        pending
    );
    assert!(matches!(
        write_workspace(&workspace, schema("DROP TRIGGER reject_owner_decision_tag")).await?,
        BatchOutcome::Applied { .. }
    ));

    let original_apply_seconds = link.now_seconds();
    lose_reply(entry_id).await?;
    let lost = person.call(CALL, organization.as_str(), &record).await;
    if let Ok(result) = lost {
        assert!(
            matches!(result, SocketApprovalReply::Closed { .. }),
            "a lost first reply must leave no definitive answer"
        );
    }
    link.reopen_after_clock_rollback().await?;
    assert_eq!(
        link.read(proposal_state(entry_id)).await?.rows,
        original_proposal
    );
    let after = read_workspace(&workspace, state()).await?.rows;
    let author = link
        .read(Statement {
            sql: "SELECT actor_id FROM actor_persons WHERE person_id=?1",
            args: vec![text(&owner.id)],
        })
        .await?
        .rows;
    let [author_row] = author.as_slice() else {
        return Err("expected one canonical owner actor row".into());
    };
    let [author_id] = author_row.as_slice() else {
        return Err("expected the canonical owner actor ID".into());
    };
    assert_eq!(
        after,
        vec![
            vec![
                text("decisionAgent"),
                text("An earlier agent decision"),
                text(&session.1.central_session_id),
                text("superseded"),
                text(entry_id)
            ],
            vec![
                text("decisionOwner"),
                text("Adopt the revised decision"),
                author_id.clone(),
                text("current"),
                SqlValue::Null
            ],
        ]
    );
    let effects = || {
        Statement {
        sql: "SELECT (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id=?1 AND tag='decision') AS tags,
                     (SELECT count(*) FROM workspace_changes WHERE item_id=?1 AND item_kind='workLogEntry' AND change_kind='created') AS changes",
        args: vec![text(entry_id)],
    }
    };
    assert_eq!(
        read_workspace(&workspace, effects()).await?.rows,
        vec![vec![safe(1)?, safe(1)?]]
    );
    let mut retry = fixture.connect_person(&owner).await?;
    let recorded = json!({"kind":"recorded","entryId":entry_id});
    assert_eq!(
        answer(retry.call(CALL, organization.as_str(), &record).await?)?,
        recorded
    );

    // Removing only attribution must not authorize a second decision or hide the draft.
    let missing_author = text("019f0000-0000-7000-8000-000000007eff");
    let replace_author = |from: SqlValue, to: SqlValue| StatementBatch {
        alarm: AlarmUpdate::Unchanged,
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE workspace_work_log_entries SET author=?1 WHERE entry_id=?2 AND author=?3",
                args: vec![to, text(entry_id), from],
            },
            expect: RowExpectation::Exactly(1),
        }],
    };
    assert!(matches!(
        write_workspace(
            &workspace,
            replace_author(author_id.clone(), missing_author.clone())
        )
        .await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        answer(retry.call(CALL, organization.as_str(), &read).await?)?,
        recorded
    );
    assert_eq!(
        retry.call(CALL, organization.as_str(), &record).await?,
        SocketApprovalReply::Refused {
            reason: "centralFault".to_owned()
        }
    );
    // A known bot has no person binding either, but its kind rules out authorship.
    link.fixture_write(Statement {
        sql: "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
              VALUES (?1,'workspace_bot','2026-12-01T00:00:00Z','2026-12-01T00:00:00Z')",
        args: vec![missing_author.clone()],
    })
    .await?;
    assert_eq!(
        retry.call(CALL, organization.as_str(), &read).await?,
        SocketApprovalReply::Refused {
            reason: "centralFault".to_owned()
        }
    );
    let session_actor = text(&session.1.central_session_id);
    assert!(matches!(
        write_workspace(
            &workspace,
            replace_author(missing_author, session_actor.clone())
        )
        .await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        retry.call(CALL, organization.as_str(), &read).await?,
        SocketApprovalReply::Refused {
            reason: "centralFault".to_owned()
        }
    );
    assert!(matches!(
        write_workspace(&workspace, replace_author(session_actor, author_id.clone())).await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(read_workspace(&workspace, state()).await?.rows, after);

    let mut other = Person::member(organization.as_str(), link.now_seconds())?;
    expect_ok(
        fixture
            .post_private(
                REVISIONS,
                &json!({
                    "kind":"person","organizationId":organization,"personId":other.id,
                    "subjectId":other.subject,"revision":other.revision,"state":"active",
                }),
                Vec::new(),
            )
            .await?,
    )?;
    let mut denied = fixture.connect_person(&other).await?;
    assert_eq!(
        denied.call(CALL, organization.as_str(), &record).await?,
        SocketApprovalReply::Refused {
            reason: "notPermitted".to_owned()
        }
    );
    // `approval:decide` alone no longer witnesses an owner decision.
    other.permissions.push("approval:decide".to_owned());
    let mut decider = fixture.connect_person(&other).await?;
    assert_eq!(
        decider.call(CALL, organization.as_str(), &record).await?,
        SocketApprovalReply::Refused {
            reason: "notPermitted".to_owned()
        }
    );
    // A second Owner-tier witness, once a member of the workspace.
    other.permissions.push("workspace:joinAny".to_owned());
    let mut competitor = fixture.connect_person(&other).await?;
    competitor
        .join_as_owner(organization.as_str(), workspace.as_str())
        .await?;
    assert_eq!(
        answer(
            competitor
                .call(CALL, organization.as_str(), &record)
                .await?
        )?,
        json!({"kind":"conflict"})
    );
    assert_eq!(read_workspace(&workspace, state()).await?.rows, after);
    assert_eq!(
        read_workspace(&workspace, effects()).await?.rows,
        vec![vec![safe(1)?, safe(1)?]]
    );
    // An entry-first covering scan visits tags alphabetically. The approval replay
    // must reconstruct the submitted order regardless of that available scan.
    assert!(matches!(
        write_workspace(
            &workspace,
            schema("CREATE INDEX owner_decision_fixture_tag_scan ON workspace_work_log_tags(entry_id, tag, work_log_tag_id)"),
        ).await?,
        BatchOutcome::Applied { .. }
    ));
    let observed = owner_decision_race::check_concurrent_owner_decision(
        fixture,
        &read_workspace,
        &control_workspace,
        &session,
        &workspace,
        draft.project_id,
        [&owner, &other],
    )
    .await;
    assert!(matches!(
        write_workspace(
            &workspace,
            schema("DROP INDEX owner_decision_fixture_tag_scan"),
        )
        .await?,
        BatchOutcome::Applied { .. }
    ));
    observed?;

    // The ordinary Workspace request journal can no longer answer this old action.
    const WORKSPACE_REPLY_WINDOW_SECONDS: u64 = 24 * 60 * 60;
    link.advance(WORKSPACE_REPLY_WINDOW_SECONDS + 1).await?;
    let late_seconds = link.now_seconds();
    assert!(late_seconds - original_apply_seconds > i64::try_from(WORKSPACE_REPLY_WINDOW_SECONDS)?);
    let signed_in_again = Person::witnessing_owner(organization.as_str(), late_seconds)?;
    let mut late_retry = fixture.connect_person(&signed_in_again).await?;
    assert_eq!(
        answer(
            late_retry
                .call(CALL, organization.as_str(), &record)
                .await?
        )?,
        recorded
    );
    assert_eq!(read_workspace(&workspace, state()).await?.rows, after);
    assert_eq!(
        read_workspace(&workspace, effects()).await?.rows,
        vec![vec![safe(1)?, safe(1)?]]
    );
    owner_decision_removal::check_removed_owner_replay(
        fixture,
        &read_workspace,
        &workspace,
        entry_id,
    )
    .await
}

/// Seed a real Session proposal for the signed-in approval CLI's owning socket journey.
pub async fn propose_owner_decision_for_cli(
    socket: &mut reqwest_websocket::WebSocket,
    organization: &fleet_identity_protocol::OrganizationId,
    machine: &workspace_ids::MachineId,
) -> Result<(WorkspaceId, WorkLogEntryId)> {
    let session = bind(socket, organization, machine, "owner-decision-cli").await?;
    let workspace: WorkspaceId = crate::session_link_scenarios::SESSION_WORKSPACE.parse()?;
    let project_id = create_decision_project(socket, &session, &workspace).await?;
    let proposed = workspace_call(
        socket,
        0x7e05,
        &session,
        &workspace,
        Op::ProposeOwnerDecision {
            draft: OwnerDecisionDraft {
                project_id,
                body: "Record the decision from the approval CLI"
                    .to_owned()
                    .try_into()?,
                tags: vec!["decision".to_owned().try_into()?],
                supersedes: None,
                deliverable_id: None,
            },
        },
    )
    .await?;
    match proposed.result {
        WorkspaceResult::Done(WorkspaceAnswer::OwnerDecisionProposed { entry_id }) => {
            Ok((workspace, entry_id))
        }
        _ => Err("the enrolled Session did not propose the CLI draft".into()),
    }
}

async fn create_decision_project(
    socket: &mut reqwest_websocket::WebSocket,
    session: &(
        workspace_ids::SessionRef,
        central_link_protocol::SessionRequestProof,
    ),
    workspace: &WorkspaceId,
) -> Result<workspace_ids::ProjectId> {
    let area = workspace_call(
        socket,
        0x7e01,
        session,
        workspace,
        Op::CreateArea {
            name: "Decisions".to_owned().try_into()?,
            description: "A real decision fixture".to_owned().try_into()?,
        },
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Area(area_id),
        ..
    }) = area.result
    else {
        return Err("could not create the decision fixture area".into());
    };
    let project = workspace_call(
        socket,
        0x7e02,
        session,
        workspace,
        Op::CreateProject {
            area_id,
            title: "Owner decisions".to_owned().try_into()?,
            description: "A real decision fixture".to_owned().try_into()?,
            lead: None,
        },
    )
    .await?;
    let WorkspaceResult::Done(WorkspaceAnswer::Created {
        item: ItemRef::Project(project_id),
        ..
    }) = project.result
    else {
        return Err("could not create the decision fixture project".into());
    };
    Ok(project_id)
}

fn answer(reply: SocketApprovalReply) -> Result<Value> {
    Ok(serde_json::from_slice(&reply.answer()?)?)
}

fn proposal_state(entry_id: &WorkLogEntryId) -> Statement {
    Statement {
        sql: "SELECT * FROM approval_owner_decision_proposals WHERE entry_id=?1",
        args: vec![text(entry_id)],
    }
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn safe(value: i64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(value.try_into()?))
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
