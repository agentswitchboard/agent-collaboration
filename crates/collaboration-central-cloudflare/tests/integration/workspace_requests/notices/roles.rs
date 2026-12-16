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

// Fixture-stamp one undrained change after the last completed request. Both
// stores then take their normal public drain path, including the cursor commit.
async fn pending_post(f: &Fixture, thread: &m::ThreadId, addresses: &str) -> m::ChangeId {
    let post_id: m::PostId = id(7290);
    let change_id: m::ChangeId = id(7291);
    f.workspace_batch(
        "INSERT INTO workspace_posts(post_id,thread_id,author,body,addressees,created_at,updated_at,created_position)
         SELECT ?,thread_id,creator,'Pending post',?,created_at,updated_at,(SELECT MAX(position)+1 FROM workspace_changes)
         FROM workspace_threads WHERE thread_id=?",
        vec![text(&post_id),text(addresses),text(thread)]
    ).await;
    f.workspace_batch(
        "INSERT INTO workspace_changes(change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at)
         SELECT ?,created_position,'posted','post',post_id,thread_id,author,created_at,updated_at
         FROM workspace_posts WHERE post_id=?",
        vec![text(&change_id),text(&post_id)]
    ).await;
    change_id
}

#[tokio::test]
async fn deliverable_notice_reaches_only_the_current_holder_after_member_leaves() {
    let f = Fixture::new().await;
    let area = f.area(7260).await;
    let project = f.project(7261, area.clone()).await;
    let deliverable = f.deliverable(7262, project).await;
    let thread = f.thread(7263, area).await;
    let (_, departed) = joined_observer(&f, &thread).await;
    let mut address = session(&f.caller);
    address.session_id = "former-holder".parse().unwrap();
    let (_, former) = f.bind_fixture_session(address.clone(), &f.workspace).await;
    address.session_id = "current-holder".parse().unwrap();
    let (_, current) = f.bind_fixture_session(address, &f.workspace).await;
    assert_ne!(departed, current);
    assert_ne!(former, current);
    assert_ne!(departed, former);
    f.workspace_batch(
        "UPDATE workspace_thread_members SET left_at=updated_at WHERE thread_id=? AND actor_identity_id=? AND left_at IS NULL",
        vec![text(&thread),text(&departed)]
    ).await;
    for (number, holder, ended) in [
        (7264, &former, text("2026-12-10T00:00:00Z")),
        (7265, &current, SqlValue::Null),
    ] {
        f.workspace_batch(
            "INSERT INTO workspace_deliverable_roles(deliverable_role_id,deliverable_id,role,holder,granted_at,ended_at,created_at,updated_at,created_position)
             VALUES (?,?,'implementer',?,'2026-12-09T00:00:00Z',?,'2026-12-09T00:00:00Z','2026-12-09T00:00:00Z',
                (SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_deliverable_roles))",
            vec![text(id::<m::DeliverableRoleId>(number)),text(&deliverable),text(holder),ended]
        ).await;
    }
    let addresses = m::encode_json(&vec![m::Addressee::DeliverableRole {
        deliverable_id: deliverable,
        role: m::DeliverableRole::Implementer,
    }])
    .unwrap();
    let change = pending_post(&f, &thread, &addresses).await;
    let runtime = f.host.central(&f.caller.organization_id).await;

    let result = runtime.drain_workspace(&f.workspace).await.unwrap();
    let recipients = runtime
        .statement_host()
        .read(Statement {
            sql: "SELECT w.recipient_actor FROM mail_notification_window_items i
             JOIN mail_notification_windows w ON w.window_id=i.window_id
             WHERE i.workspace_id=? AND i.thread_id=? AND i.change_id=?",
            args: vec![text(&f.workspace), text(&thread), text(change)],
        })
        .await
        .unwrap();
    f.host.close().await;
    assert_eq!(result.window_items_added, 1);
    assert_eq!(result.skipped_recipients, 0);
    assert_eq!(recipients.rows, vec![vec![text(current)]]);
}

async fn assert_pending_post_corrupt(addresses: &str, expected_column: &str) {
    let f = Fixture::new().await;
    let area = f.area(7270).await;
    let thread = f.thread(7271, area).await;
    pending_post(&f, &thread, addresses).await;
    let runtime = f.host.central(&f.caller.organization_id).await;
    let result = runtime.drain_workspace(&f.workspace).await;
    f.host.close().await;
    assert_eq!(
        result.unwrap_err(),
        central_storage::StoreFailure::Corrupt {
            reason: central_storage::CorruptReason::BadValue {
                column: expected_column.to_owned()
            }
        }
    );
}

#[tokio::test]
async fn drain_attributes_malformed_document_to_post_addressees() {
    assert_pending_post_corrupt("{", "workspace_posts.addressees").await;
}

#[tokio::test]
async fn drain_attributes_string_element_to_post_record() {
    assert_pending_post_corrupt(r#"["abc"]"#, "workspace_posts").await;
}
