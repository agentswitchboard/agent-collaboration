//! Lost answers, final-statement rollback and the person create's authority.
use super::support::*;
use std::time::Duration;

#[expect(
    clippy::panic_in_result_fn,
    reason = "Lost-answer recovery must expose the first committed answer through the owning reopened store."
)]
#[tokio::test]
async fn lost_create_answer_recovers_identical_result_after_reopen() -> Result<()> {
    let f = ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    let operation = operation(0x741);
    let operation_id: workspace_model::RequestId = operation.clone().try_into()?;
    assert!(
        f.runtime()
            .await
            .control::<bool>("lose-reply", &operation_id)
            .await?
    );
    // A committed create whose answer was lost is never refused: the link
    // closes unanswered (1011) and the same operation reads the outcome.
    let lost = f
        .person_call_closed(
            &owner,
            "createOrganizationWorkspace",
            json!({"operationId":operation,"name":"Lost answer","description":"Retained description"}),
        )
        .await?;
    assert_eq!(
        lost, 1011,
        "the lost create answer must not become a refusal"
    );
    assert_eq!(
        f.read("SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records)").await.rows,
        vec![vec![number(1), number(1), number(2)]],
        "the lost answer followed a real complete commit"
    );
    assert_eq!(
        f.read("SELECT workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id FROM workspace_members").await.rows,
        vec![vec![text(&operation), text(signed::OWNER), text("workspace_manager"), text("active"), number(1), text("creator"), text(signed::OWNER)]],
        "the committed create enrolled its creator once"
    );
    assert_eq!(
        f.read("SELECT workspace_id,target_person_id,action,origin,new_role FROM workspace_member_events").await.rows,
        vec![vec![text(&operation), text(signed::OWNER), text("created"), text("creator"), text("workspace_manager")]]
    );
    let before = durable_effects(&f).await;
    crash(&f).await;
    let recovered = create(
        &f,
        &owner,
        &operation,
        "Lost answer",
        "Retained description",
    )
    .await?;
    assert_eq!(
        recovered,
        created(&operation, "Lost answer", "Retained description"),
        "reopen replay returns the first retained answer"
    );
    assert!(
        durable_effects(&f).await == before,
        "recovery rewrote the directory, answer, actor or audit"
    );
    assert_eq!(
        create(
            &f,
            &owner,
            &operation,
            "Lost answer",
            "Retained description"
        )
        .await?,
        recovered
    );
    f.close().await;
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "A real trigger on the final ledger cleanup statement must roll back all earlier prepared effects."
)]
#[tokio::test]
async fn last_ledger_statement_failure_rolls_back_create_record_and_actor_then_retry_applies_once()
-> Result<()> {
    let f = ready().await;
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    let earlier = operation(0x744);
    assert_eq!(
        create(&f, &owner, &earlier, "Earlier real create", "").await?,
        created(&earlier, "Earlier real create", "")
    );
    f.clock.advance(Duration::from_secs(86_401))?;
    f.runtime().await;
    let mut other = signed::Person::member(ORG, f.clock_time())?;
    other.permissions = vec!["workspace:create".to_owned()];
    // request_log::retain ends with this DELETE. A real older create makes
    // its expired row eligible, so the final cleanup statement must visit it.
    apply(&f, "CREATE TRIGGER fail_setup_ledger BEFORE DELETE ON runtime_request_log BEGIN SELECT RAISE(ABORT,'fixture last setup statement failure'); END", vec![]).await;
    let before = all_effects(&f).await;
    let operation = operation(0x743);
    let body = json!({"operationId":operation,"name":"Atomic","description":"atomic description"});
    let failed = f
        .person_call(&other, "createOrganizationWorkspace", body.clone())
        .await?;
    assert_eq!(failed, central_fault());
    assert!(
        all_effects(&f).await == before,
        "final ledger failure partially committed directory, audit, actor or ledger"
    );
    apply(&f, "DROP TRIGGER fail_setup_ledger", vec![]).await;
    let healthy = f
        .person_answer(&other, "createOrganizationWorkspace", body)
        .await?;
    assert_eq!(
        healthy,
        created(&operation, "Atomic", "atomic description"),
        "the same operation applies after rollback"
    );
    assert_eq!(
        f.read("SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM signin_change_records),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM actor_identities),(SELECT COUNT(*) FROM workspace_members),(SELECT COUNT(*) FROM workspace_member_events)").await.rows,
        vec![vec![number(2), number(3), number(1), number(2), number(2), number(2)]]
    );
    assert_eq!(
        create(&f, &other, &operation, "Atomic", "atomic description").await?,
        healthy
    );
    f.close().await;
    Ok(())
}

fn setup_machine_caller(
    machine: &str,
    enrollment: &str,
) -> Result<super::super::super::support::FixtureCaller> {
    Ok(super::super::super::support::machine_caller(
        ORG.to_owned().try_into()?,
        workspace_model::Caller::Session(workspace_ids::SessionRef {
            machine_id: machine.parse()?,
            session_id: "setup-origin-machine".to_owned().try_into()?,
        }),
        enrollment.to_owned(),
        NOW_SECONDS,
    ))
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Origin, machine-row and allowance assertions over a real person create propagate fixture errors."
)]
#[tokio::test]
async fn person_create_records_checked_origin_without_machine_rights() -> Result<()> {
    let f = ready().await;
    let caller = setup_machine_caller(
        "019f0000-0000-7000-8000-00000000d752",
        "019f0000-0000-7000-8000-00000000d753",
    )?;
    super::super::super::support::seed_enrollment(&f.host, &caller, "[]", NOW_SECONDS).await;
    let machines = f
        .read("SELECT * FROM login_machines ORDER BY machine_id")
        .await;
    let approvals = f
        .read("SELECT * FROM login_machine_approvals ORDER BY approval_id")
        .await;
    let operation = operation(0x742);
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    assert_eq!(
        create(&f, &owner, &operation, "Person origin", "").await?,
        created(&operation, "Person origin", "")
    );
    assert_eq!(f.read("SELECT request_id,kind,origin,actor_person_id,permission_checked,target_id FROM signin_change_records WHERE kind='workspaceCreated'").await.rows,vec![vec![text(&operation),text("workspaceCreated"),text("person"),text(signed::OWNER),text("workspace:create"),text(&operation)]]);
    assert_eq!(
        f.read("SELECT * FROM login_machines ORDER BY machine_id")
            .await,
        machines
    );
    assert_eq!(
        f.read("SELECT * FROM login_machine_approvals ORDER BY approval_id")
            .await,
        approvals
    );
    let request = workspace_model::WorkspaceRequest {
        request_id: Some(operation_id(0x754)?),
        workspace_id: Some(operation.clone().try_into()?),
        operation: workspace_model::WorkspaceOperation::CreateArea {
            name: "Allowed control".to_owned().try_into()?,
            description: "Test description".to_owned().try_into()?,
        },
    };
    let denied = f.host.request(&caller, request.clone()).await?;
    assert!(
        matches!(
            denied.result,
            workspace_model::WorkspaceResult::Refused(
                workspace_model::RefusalReason::WorkspaceNotAllowed
            )
        ),
        "person create grants no ordinary machine allowance"
    );
    f.execute(
        collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
        vec![
            text(serde_json::to_string(&vec![&operation])?),
            text(caller.caller.machine_id()),
        ],
    )
    .await;
    let workspace_model::Caller::Session(address) = caller.caller.clone() else {
        return Err("the machine allowance control needs a bound session".into());
    };
    let (caller, _) = super::super::super::support::bind_fixture_session(
        &f.host,
        &caller,
        address,
        &operation.parse()?,
    )
    .await;
    let allowed = f.host.request(&caller, request).await?;
    assert!(
        matches!(allowed.result, workspace_model::WorkspaceResult::Done(_)),
        "explicit machine allowance still enables its normal request"
    );
    f.close().await;
    Ok(())
}

fn operation_id(serial: u16) -> Result<workspace_model::RequestId> {
    Ok(operation(serial).try_into()?)
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Generic and person creates share one directory; assertions propagate fixture errors."
)]
#[tokio::test]
async fn generic_create_trims_names_defaults_description_and_shares_name_uniqueness() -> Result<()>
{
    let f = ready().await;
    let caller = setup_machine_caller(
        "019f0000-0000-7000-8000-00000000d762",
        "019f0000-0000-7000-8000-00000000d763",
    )?;
    super::super::super::support::seed_enrollment(&f.host, &caller, "[]", NOW_SECONDS).await;
    let workspace_model::Caller::Session(address) = &caller.caller else {
        return Err("generic workspace create fixture requires a session".into());
    };
    let batch = collaboration_central_conformance::workspace_schema_fixture::seed_workspace_session(
        &operation(0x767).parse()?,
        &signed::fresh_request_id(NOW_SECONDS)?.parse()?,
        address,
        &caller.enrollment_id.clone().try_into()?,
        chrono::DateTime::from_timestamp(NOW_SECONDS, 0).ok_or("fixture time outside range")?,
    );
    assert!(matches!(
        f.runtime().await.run_batch(batch).await?,
        central_storage::BatchOutcome::Applied { .. }
    ));
    let request = |serial, name: &str| -> Result<workspace_model::WorkspaceRequest> {
        Ok(workspace_model::WorkspaceRequest {
            request_id: Some(operation_id(serial)?),
            workspace_id: None,
            operation: workspace_model::WorkspaceOperation::CreateWorkspace {
                name: name.to_owned().try_into()?,
            },
        })
    };
    let created_generic = f
        .host
        .request(&caller, request(0x764, "  Shared name  ")?)
        .await?;
    assert!(matches!(
        created_generic.result,
        workspace_model::WorkspaceResult::Done(
            workspace_model::WorkspaceAnswer::WorkspaceCreated { .. }
        )
    ));
    assert_eq!(
        f.read("SELECT name,description FROM directory_workspaces ORDER BY name")
            .await
            .rows,
        vec![
            vec![text("Shared name"), text("")],
            vec![text("Workspace"), text("")]
        ]
    );
    let duplicate = f
        .host
        .request(&caller, request(0x765, "shared NAME")?)
        .await?;
    assert!(matches!(
        duplicate.result,
        workspace_model::WorkspaceResult::Refused(
            workspace_model::RefusalReason::WorkspaceNameInUse { .. }
        )
    ));
    let owner = signed::Person::owner(ORG, NOW_SECONDS)?;
    assert_eq!(
        create(&f, &owner, &operation(0x766), "SHARED NAME", "").await?,
        refused("nameInUse")
    );
    assert_eq!(
        f.read("SELECT COUNT(*) FROM directory_workspaces")
            .await
            .rows,
        vec![vec![number(2)]]
    );
    f.close().await;
    Ok(())
}
