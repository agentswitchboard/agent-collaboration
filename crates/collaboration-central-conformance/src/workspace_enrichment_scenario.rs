//! A missing creator costs one name, never a thread, a cursor or a retained decision.
#[path = "historical_workspace_names.rs"]
mod historical_names;
pub use historical_names::check_historical_names;

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::send_frame,
    machine_link_boundary::mail_fixture_correlation,
    session_actor_history_scenario::{created, workspace_call},
    session_admission_scenarios::{assert_binding_state, bind, receive_request_answer},
    session_link_scenarios::SESSION_WORKSPACE,
};
use central_link_protocol::{
    DataFrame, LinkFrame, RequestRefusal, RequestScope, RequestStatusAnswer, RequestStatusQuery,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::{
    ActorIdentityId, ActorView, Caller, Identity, ItemRef, ItemView, ListCursor, ListOrder,
    ListQuery, RefusalReason, SessionActorLiveness, WorkspaceAnswer, WorkspaceOperation as Op,
    WorkspaceReply, WorkspaceResult,
};

pub async fn check_missing_creator(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    read_central: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    read_workspace: impl AsyncFn(
        &WorkspaceId,
        Statement,
    ) -> std::result::Result<ReadOutcome, StoreFailure>,
    apply_workspace: impl AsyncFn(
        &WorkspaceId,
        StatementBatch,
    ) -> std::result::Result<BatchOutcome, StoreFailure>,
    counts: impl AsyncFn() -> std::result::Result<[usize; 5], StoreFailure>,
) -> Result<()> {
    let workspace = SESSION_WORKSPACE.parse()?;
    let creator = bind(socket, organization, &machine, "thread-creator").await?;
    let (ItemRef::Area(area_id), _) = created(
        workspace_call(
            socket,
            0xe901,
            &creator,
            &workspace,
            Op::CreateArea {
                name: "Enrichment".to_owned().try_into()?,
                description: "Thread creator lookup".to_owned().try_into()?,
            },
        )
        .await?,
    )?
    else {
        return Err("expected an area".into());
    };
    let create_thread = |title: &str| -> Result<Op> {
        Ok(Op::CreateThread {
            area_id: area_id.clone(),
            title: title.to_owned().try_into()?,
            body: "First post".to_owned().try_into()?,
            addressees: vec![],
        })
    };
    let (healthy, first_position) = created(
        workspace_call(
            socket,
            0xe902,
            &creator,
            &workspace,
            create_thread("Healthy")?,
        )
        .await?,
    )?;
    let (ItemRef::Thread(thread_id), middle_position) = created(
        workspace_call(
            socket,
            0xe903,
            &creator,
            &workspace,
            create_thread("Missing creator")?,
        )
        .await?,
    )?
    else {
        return Err("expected a thread".into());
    };
    let (newest, newest_position) = created(
        workspace_call(
            socket,
            0xe909,
            &creator,
            &workspace,
            create_thread("Also healthy")?,
        )
        .await?,
    )?;
    let missing: ActorIdentityId = "019f0000-0000-7000-8000-00000000e904".parse()?;
    assert!(
        read_central(Statement {
            sql: "SELECT actor_id FROM actor_identities WHERE actor_id=?",
            args: vec![SqlValue::Text(missing.to_string())],
        })
        .await?
        .rows
        .is_empty()
    );
    let replace_creator = |from: &str, to: &str| StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE workspace_threads SET creator=? WHERE thread_id=? AND creator=?",
                args: vec![
                    SqlValue::Text(to.into()),
                    SqlValue::Text(thread_id.to_string()),
                    SqlValue::Text(from.into()),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    let original = creator.1.central_session_id.as_str();
    assert!(matches!(
        apply_workspace(&workspace, replace_creator(original, missing.as_str())).await?,
        BatchOutcome::Applied { .. }
    ));

    let known: ActorIdentityId = original.parse()?;
    let mut expected = [
        (newest, known.clone(), newest_position),
        (
            ItemRef::Thread(thread_id.clone()),
            missing.clone(),
            middle_position,
        ),
        (healthy.clone(), known.clone(), first_position),
    ];
    let named = ActorView {
        actor_identity_id: known,
        identity: Identity::AgentSession {
            session: creator.0.clone(),
        },
        session_liveness: Some(SessionActorLiveness::Active),
    };
    let list = |cursor, limit: u16| -> Result<Op> {
        Ok(Op::List {
            query: ListQuery::Threads {
                area_id: Some(area_id.clone()),
                followed_only: false,
            },
            cursor,
            limit: limit.try_into()?,
        })
    };
    let mut key = 0xea00;
    for order in [ListOrder::NewestFirst, ListOrder::OldestFirst] {
        for limit in 1..=3u16 {
            let mut cursor = Some(ListCursor::start(order));
            for chunk in expected.chunks(usize::from(limit)) {
                key += 1;
                let start = cursor.ok_or("premature end of thread history")?;
                let page =
                    workspace_call(socket, key, &creator, &workspace, list(start, limit)?).await?;
                let WorkspaceResult::Done(WorkspaceAnswer::Page { items, next_cursor }) =
                    &page.result
                else {
                    return Err(format!("thread list {order:?} limit {limit}: {page:?}").into());
                };
                assert_eq!(items.len(), chunk.len());
                for (item, (id, actor, _)) in items.iter().zip(chunk) {
                    assert_eq!(&item.item_ref(), id);
                    assert!(
                        matches!(item, ItemView::Thread { thread, .. } if &thread.creator == actor)
                    );
                }
                let last = chunk.last().ok_or("empty expected page")?;
                assert_eq!(
                    *next_cursor,
                    (Some(last) != expected.last()).then(|| start.continue_past(last.2))
                );
                if chunk.iter().any(|row| row.1 == named.actor_identity_id) {
                    assert_eq!(page.actors.as_slice(), std::slice::from_ref(&named));
                } else {
                    assert!(page.actors.is_empty());
                }
                cursor = *next_cursor;
            }
            assert!(cursor.is_none());
        }
        expected.reverse();
    }

    // Keep the same stored history. Select the healthy head, the mixed page and just the gap.
    let start = ListCursor::start(ListOrder::NewestFirst);
    for (label, cursor, limit, standings) in [
        ("known", start, 1, 1),
        ("mixed", start, 3, 1),
        ("unknown", start.continue_past(newest_position), 1, 0),
    ] {
        let reader = bind(socket, organization, &machine, &format!("cost-{label}")).await?;
        assert_binding_state(&read_central, &reader.1, "unconfirmed").await?;
        for confirmation in [1, 0] {
            key += 1;
            let before = counts().await?;
            let reply =
                workspace_call(socket, key, &reader, &workspace, list(cursor, limit)?).await?;
            let mut delta = counts().await?;
            for (value, prior) in delta.iter_mut().zip(before) {
                *value = value
                    .checked_sub(prior)
                    .ok_or("read counters reset during list")?;
            }
            let [writes, transactions, alarms, loan_writes, loan_alarms] = delta;
            eprintln!(
                "list {label} confirmation={confirmation}: writes={writes}, standings={transactions}, alarm publications={alarms}, loan writes={loan_writes}, loan alarms={loan_alarms}"
            );
            assert_eq!((loan_writes, loan_alarms), (0, 0));
            assert!(
                matches!(reply.result, WorkspaceResult::Done(WorkspaceAnswer::Page { ref items, .. }) if items.len() == usize::from(limit))
            );
            assert_eq!(reply.actors.len(), standings);
            // D111 fences even a confirmed attachment with one guarded no-op UPDATE.
            assert_eq!(writes, 1);
            assert_eq!(transactions, standings);
            assert_eq!(alarms, 0, "a read leaves the stored alarm alone");
            assert_binding_state(&read_central, &reader.1, "confirmed").await?;
        }
    }

    let reader = bind(socket, organization, &machine, "thread-reader").await?;
    assert_binding_state(&read_central, &reader.1, "unconfirmed").await?;
    let show = |item| Op::Show { item };
    let historical = workspace_call(
        socket,
        0xe905,
        &reader,
        &workspace,
        show(ItemRef::Thread(thread_id.clone())),
    )
    .await?;
    assert!(matches!(
        historical.result,
        WorkspaceResult::Done(WorkspaceAnswer::Item { item: ItemView::Thread { thread, .. } })
            if thread.thread_id == thread_id && thread.creator == missing
    ));
    assert!(historical.actors.is_empty());
    assert_binding_state(&read_central, &reader.1, "confirmed").await?;
    let good = workspace_call(socket, 0xe906, &reader, &workspace, show(healthy.clone())).await?;
    assert!(
        matches!(&good.result, WorkspaceResult::Done(WorkspaceAnswer::Item { item }) if item.item_ref() == healthy)
    );
    assert!(
        good.actors
            .iter()
            .any(|actor| actor.actor_identity_id.as_str() == original)
    );
    assert_binding_state(&read_central, &reader.1, "confirmed").await?;

    // The reader is not a participant and cannot replace a missing creator.
    let reader_id = reader.1.central_session_id.as_str();
    // Resolve stores NotCreator before looking up the missing actor for the reply.
    const RESOLVE: u32 = 0xe907;
    let resolve = || Op::ResolveThread {
        thread_id: thread_id.clone(),
        closing_post: None,
    };
    let request_id = String::from(mail_fixture_correlation(RESOLVE)?);
    let retained = || Statement {
        sql: "SELECT caller,answer FROM workspace_request_log WHERE request_id=?",
        args: vec![SqlValue::Text(request_id.clone())],
    };
    let refusal = RefusalReason::NotCreator {
        creator: missing.clone(),
    };
    let refused = WorkspaceReply {
        result: WorkspaceResult::Refused(refusal.clone()),
        actors: vec![],
    };
    assert!(
        read_workspace(&workspace, retained())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        workspace_call(socket, RESOLVE, &reader, &workspace, resolve()).await?,
        refused
    );
    let logged = read_workspace(&workspace, retained()).await?;
    assert_eq!(
        logged.rows,
        vec![vec![
            SqlValue::Text(reader_id.into()),
            SqlValue::Text(serde_json::to_string(&WorkspaceResult::Refused(
                RefusalReason::NotCreator {
                    creator: missing.clone()
                }
            ))?),
        ]]
    );

    // A fresh evaluation would now succeed. Replay must still enrich the retained refusal.
    assert!(matches!(
        apply_workspace(&workspace, replace_creator(missing.as_str(), reader_id)).await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        workspace_call(socket, RESOLVE, &reader, &workspace, resolve()).await?,
        refused
    );
    let correlation_id = mail_fixture_correlation(0xe914)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::RequestStatus {
            correlation_id: correlation_id.clone(),
            caller: Caller::Session(reader.0.clone()),
            session_proof: Some(reader.1.clone()),
            query: RequestStatusQuery {
                request_id: request_id.parse()?,
                scope: RequestScope::Workspace(workspace.clone()),
            },
        }),
    )
    .await?;
    let DataFrame::RequestStatusReply {
        correlation_id: returned,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the retained resolve status".into());
    };
    assert_eq!(returned, correlation_id);
    assert_eq!(
        *result,
        RequestStatusAnswer::Refused(RequestRefusal::Workspace(refusal))
    );
    // A successful retained write names only the item, never a display actor.
    let correlation_id = mail_fixture_correlation(0xe915)?;
    send_frame(
        socket,
        LinkFrame::Data(DataFrame::RequestStatus {
            correlation_id: correlation_id.clone(),
            caller: Caller::Session(creator.0.clone()),
            session_proof: Some(creator.1.clone()),
            query: RequestStatusQuery {
                request_id: String::from(mail_fixture_correlation(0xe903)?).parse()?,
                scope: RequestScope::Workspace(workspace.clone()),
            },
        }),
    )
    .await?;
    let DataFrame::RequestStatusReply {
        correlation_id: returned,
        result,
    } = receive_request_answer(socket).await?
    else {
        return Err("expected the retained creation status".into());
    };
    assert_eq!(returned, correlation_id);
    assert_eq!(
        *result,
        RequestStatusAnswer::Answered(central_link_protocol::ReplyPayload::Workspace(
            WorkspaceReply {
                result: WorkspaceResult::Done(WorkspaceAnswer::Created {
                    item: ItemRef::Thread(thread_id.clone()),
                    position: middle_position
                }),
                actors: vec![],
            }
        ))
    );
    assert_eq!(read_workspace(&workspace, retained()).await?, logged);
    assert_eq!(
        workspace_call(socket, 0xe908, &reader, &workspace, show(healthy)).await?,
        good
    );
    Ok(())
}

/// Hosts supply their test-only fault selectors without a production dependency on a fixture.
pub struct ReadStages<T> {
    pub caller: T,
    pub workspace: T,
    pub items: T,
    pub confirmation: T,
    pub identity: T,
    pub standing: T,
}

pub async fn check_read_faults<T: Copy>(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    stages: ReadStages<T>,
    arm: impl AsyncFn(T, StoreFailure) -> Result<()>,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let workspace = SESSION_WORKSPACE.parse()?;
    let reader = bind(socket, organization, &machine, "fault-reader").await?;
    let operation = Op::List {
        query: ListQuery::Threads {
            area_id: None,
            followed_only: false,
        },
        cursor: ListCursor::start(ListOrder::NewestFirst),
        limit: 3.try_into()?,
    };
    let mut key = 0xec00;
    for stage in [
        stages.caller,
        stages.workspace,
        stages.items,
        stages.confirmation,
    ] {
        for failure in [StoreFailure::Unavailable, StoreFailure::AnswerLost] {
            arm(stage, failure).await?;
            key += 1;
            let reply = workspace_call(socket, key, &reader, &workspace, operation.clone()).await?;
            assert_eq!(reply.result, WorkspaceResult::CentralUnavailable);
            assert!(reply.actors.is_empty());
            assert_binding_state(&read, &reader.1, "unconfirmed").await?;
        }
    }
    let mut expected =
        workspace_call(socket, 0xed00, &reader, &workspace, operation.clone()).await?;
    assert!(
        matches!(&expected.result, WorkspaceResult::Done(WorkspaceAnswer::Page { items, .. }) if items.len() == 3)
    );
    assert!(!expected.actors.is_empty());
    assert_binding_state(&read, &reader.1, "confirmed").await?;
    expected.actors.clear();
    for stage in [stages.identity, stages.standing] {
        for failure in [
            StoreFailure::Unavailable,
            StoreFailure::AnswerLost,
            StoreFailure::Corrupt {
                reason: central_storage::CorruptReason::BadValue {
                    column: "fixture".into(),
                },
            },
        ] {
            arm(stage, failure).await?;
            key += 1;
            let reply = workspace_call(socket, key, &reader, &workspace, operation.clone()).await?;
            assert_eq!(reply, expected);
        }
    }
    Ok(())
}

/// Both real host sinks must emit the two failed lookups of each kind exactly once each.
pub fn check_display_warnings(logs: &str) {
    let warnings = logs
        .lines()
        .filter(|line| line.contains("unresolved display actors"))
        .collect::<Vec<_>>();
    for reason in [
        "LookupFailed(Unavailable)",
        "LookupFailed(AnswerLost)",
        "LookupFailed(Corrupt)",
    ] {
        assert_eq!(
            warnings.iter().filter(|line| line.contains(reason)).count(),
            2,
            "{reason}"
        );
    }
    assert!(warnings.iter().any(|line| line.contains("NoIdentity")));
    assert!(warnings.iter().any(|line| line.contains("Contradictory")));
    for line in warnings {
        for field in ["organization", "workspace", "AgentReply", "count", "reason"] {
            assert!(line.contains(field), "missing warning field: {field}");
        }
        for private in [
            "019f0000-0000-7000-8000-00000000e904",
            "thread-creator",
            "historical-author",
            "Historical author",
            "fault-reader",
            "fixture",
            "actor_id",
            "session_id",
        ] {
            assert!(!line.contains(private), "private field in display warning");
        }
    }
}
