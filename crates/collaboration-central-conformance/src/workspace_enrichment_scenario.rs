//! A missing thread creator must affect only the reply that needs its actor view.
use crate::{
    ConformanceResult as Result,
    machine_link_boundary::mail_fixture_correlation,
    session_actor_history_scenario::{created, workspace_call},
    session_admission_scenarios::{assert_binding_state, bind},
    session_link_scenarios::SESSION_WORKSPACE,
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use workspace_ids::{MachineId, WorkspaceId};
use workspace_model::{
    ActorIdentityId, ItemRef, RefusalReason, WorkspaceAnswer, WorkspaceOperation as Op,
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
    let (healthy, _) = created(
        workspace_call(
            socket,
            0xe902,
            &creator,
            &workspace,
            create_thread("Healthy")?,
        )
        .await?,
    )?;
    let (ItemRef::Thread(thread_id), _) = created(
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

    let reader = bind(socket, organization, &machine, "thread-reader").await?;
    assert_binding_state(&read_central, &reader.1, "unconfirmed").await?;
    let show = |item| Op::Show { item };
    let failure = workspace_call(
        socket,
        0xe905,
        &reader,
        &workspace,
        show(ItemRef::Thread(thread_id.clone())),
    )
    .await?;
    assert_eq!(
        failure,
        WorkspaceReply {
            result: WorkspaceResult::CentralUnavailable,
            actors: vec![]
        }
    );
    assert_binding_state(&read_central, &reader.1, "unconfirmed").await?;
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
    let unknown = WorkspaceReply {
        result: WorkspaceResult::OutcomeUnknown,
        actors: vec![],
    };
    assert!(
        read_workspace(&workspace, retained())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        workspace_call(socket, RESOLVE, &creator, &workspace, resolve()).await?,
        unknown
    );
    let logged = read_workspace(&workspace, retained()).await?;
    assert_eq!(
        logged.rows,
        vec![vec![
            SqlValue::Text(original.into()),
            SqlValue::Text(serde_json::to_string(&WorkspaceResult::Refused(
                RefusalReason::NotCreator {
                    creator: missing.clone()
                }
            ))?),
        ]]
    );

    // A fresh evaluation would now succeed. Replay must still enrich the retained refusal.
    assert!(matches!(
        apply_workspace(&workspace, replace_creator(missing.as_str(), original)).await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        workspace_call(socket, RESOLVE, &creator, &workspace, resolve()).await?,
        unknown
    );
    assert_eq!(read_workspace(&workspace, retained()).await?, logged);
    assert_eq!(
        workspace_call(socket, 0xe908, &reader, &workspace, show(healthy)).await?,
        good
    );
    Ok(())
}
