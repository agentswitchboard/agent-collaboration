use super::*;

#[tokio::test]
async fn role_grant_notifies_subject_and_role_address_uses_holder_at_drain() {
    let f = Fixture::new().await;
    let area = f.area(7200).await;
    let project = f.project(7201, area.clone()).await;
    let thread = f.thread(7202, area).await;
    let (_, old_holder) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(&f.caller.organization_id).await;
    let actors = runtime
        .statement_host()
        .read(Statement {
            sql: collaboration_central_conformance::canonical_actor_readback!(
                "SELECT actor_identity_id,identity FROM canonical_actors"
            ),
            args: vec![],
        })
        .await
        .unwrap();
    let current_holder: m::ActorIdentityId = actors
        .rows
        .iter()
        .find_map(|row| match (&row[0], &row[1]) {
            (SqlValue::Text(id), SqlValue::Text(identity)) if identity.contains("test-session") => {
                Some(id.parse().unwrap())
            }
            _ => None,
        })
        .unwrap();
    let granted = f
        .call(
            7203,
            m::WorkspaceOperation::GrantProjectRole {
                project_id: project.clone(),
                role: m::ProjectRole::Advisor,
                holder: m::ActorRef::Actor(old_holder.clone()),
            },
        )
        .await;
    assert!(matches!(
        granted.result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
    ));
    let grant = runtime.statement_host().read(Statement {
        sql: "SELECT COUNT(*) FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE w.recipient_actor=? AND i.workspace_id=? AND i.thread_id IS NULL",
        args: vec![text(&old_holder), text(&f.workspace)],
    }).await.unwrap();
    assert_eq!(
        grant.rows,
        vec![vec![SqlValue::Integer(1.try_into().unwrap())]]
    );
    let pause = serde_json::json!({"workspace":f.workspace,"point":"afterStoreApplied"});
    let _: bool = runtime.control("hold", &pause).await.unwrap();
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = f.caller.clone();
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            vec![m::Addressee::ProjectRole {
                project_id: project.clone(),
                role: m::ProjectRole::Advisor,
            }],
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7204)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
                .unwrap()
        }
    });
    let _: bool = runtime.control("until-held", &pause).await.unwrap();
    // Fixture-stamp the current assignment between workspace apply and its drain snapshot.
    f.workspace_batch("UPDATE workspace_project_roles SET holder=? WHERE project_id=? AND role='advisor' AND ended_at IS NULL", vec![text(&current_holder), text(&project)]).await;
    let _: bool = runtime.control("release", &pause).await.unwrap();
    assert!(matches!(
        pending.await.unwrap().result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { .. })
    ));
    let rows = runtime.statement_host().read(Statement {
        sql: "SELECT w.recipient_actor FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE i.workspace_id=? AND i.thread_id=? AND i.change_id=(SELECT MAX(change_id) FROM mail_notification_window_items WHERE workspace_id=i.workspace_id AND thread_id=i.thread_id) ORDER BY w.recipient_actor",
        args: vec![text(&f.workspace), text(&thread)],
    }).await.unwrap();
    let mut expected = vec![vec![text(&current_holder)], vec![text(&old_holder)]];
    expected.sort_by_key(|row| format!("{:?}", row[0]));
    assert_eq!(rows.rows, expected);
    f.host.close().await;
}
