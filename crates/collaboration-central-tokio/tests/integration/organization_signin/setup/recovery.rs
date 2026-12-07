use super::support::*;
use serde_json::json;
use std::time::Duration;

fn central_fault() -> serde_json::Value {
    json!({"kind":"refused","reason":{"kind":"centralFault"}})
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Lost-answer recovery must expose the first committed answer through the owning reopened store."
)]
#[tokio::test]
async fn lost_create_answer_recovers_identical_result_after_reopen() -> Result {
    let mut f = Fixture::new().await?;
    f.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let operation = "019f0000-0000-7000-8000-00000000d771";
    f.runtime(A)
        .await?
        .runtime()
        .lose_reply_after_apply(operation.to_owned().try_into()?);
    // A committed create whose answer was lost is never refused: the link
    // closes unanswered (1011) and the same operation reads the outcome.
    let lost = f
        .person_call_closed(
            &owner,
            "createOrganizationWorkspace",
            json!({"operationId":operation,"name":"Lost reply","description":"retained description"}),
        )
        .await?;
    assert_eq!(
        lost, 1011,
        "the lost create answer must not become a refusal"
    );
    assert_eq!(f.rows(A,"SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM signin_change_records)",vec![]).await?,vec![vec![number(1)?,number(1)?,number(2)?]],"the lost answer followed a real complete commit");
    assert_eq!(
        f.rows(A, "SELECT workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id FROM workspace_members", vec![]).await?,
        vec![vec![text(operation), text(signed::OWNER), text("workspace_manager"), text("active"), number(1)?, text("creator"), text(signed::OWNER)]],
        "the committed create enrolled its creator once"
    );
    assert_eq!(
        f.rows(A, "SELECT workspace_id,target_person_id,action,origin,new_role FROM workspace_member_events", vec![]).await?,
        vec![vec![text(operation), text(signed::OWNER), text("created"), text("creator"), text("workspace_manager")]]
    );
    let before = durable_effects(&f).await?;
    f.reopen().await?;
    let recovered = create(&f, &owner, operation, "Lost reply", "retained description").await?;
    assert_eq!(
        recovered,
        created(operation, "Lost reply", "retained description"),
        "reopen replay returns the first retained answer"
    );
    assert!(
        durable_effects(&f).await? == before,
        "recovery rewrote the directory, answer, actor, audit or membership"
    );
    assert_eq!(
        create(&f, &owner, operation, "Lost reply", "retained description").await?,
        recovered
    );
    f.close().await
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "A real trigger on the final ledger cleanup statement must roll back all earlier prepared effects."
)]
#[tokio::test]
async fn last_ledger_statement_failure_rolls_back_create_record_and_actor_then_retry_applies_once()
-> Result {
    let f = Fixture::new().await?;
    f.ready().await?;
    let owner = signed::Person::owner(A, signed::NOW_SECONDS)?;
    let expired_operation = "019f0000-0000-7000-8000-00000000d781";
    assert_eq!(
        create(&f, &owner, expired_operation, "Earlier real create", "").await?,
        created(expired_operation, "Earlier real create", "")
    );
    f.clock.advance(Duration::from_secs(86_401)).await?;
    let mut other = signed::Person::member(A, f.clock_time())?;
    other.permissions = vec!["workspace:create".to_owned()];
    // This is the actual final Statement from request_log::retain. The expired
    // row exists because a real older Create committed, so DELETE must visit it.
    f.apply(A,"CREATE TRIGGER setup_last_ledger_failure BEFORE DELETE ON runtime_request_log BEGIN SELECT RAISE(ABORT,'fixture last ledger cleanup failure'); END",vec![]).await?;
    let before = all_effects(&f).await?;
    let operation = "019f0000-0000-7000-8000-00000000d782";
    let body = json!({"operationId":operation,"name":"Rollback create","description":"atomic description"});
    let failed = f
        .person_call(&other, "createOrganizationWorkspace", body.clone())
        .await?;
    assert_eq!(failed, central_fault());
    assert!(
        all_effects(&f).await? == before,
        "final ledger failure partially committed directory/audit/actor/ledger"
    );
    f.apply(A, "DROP TRIGGER setup_last_ledger_failure", vec![])
        .await?;
    let healthy = f
        .person_answer(&other, "createOrganizationWorkspace", body)
        .await?;
    assert_eq!(
        healthy,
        created(operation, "Rollback create", "atomic description"),
        "the same operation applies after rollback"
    );
    assert_eq!(f.rows(A,"SELECT (SELECT COUNT(*) FROM directory_workspaces),(SELECT COUNT(*) FROM signin_change_records),(SELECT COUNT(*) FROM runtime_request_log),(SELECT COUNT(*) FROM actor_identities),(SELECT COUNT(*) FROM actor_persons),(SELECT COUNT(*) FROM workspace_members),(SELECT COUNT(*) FROM workspace_member_events)",vec![]).await?,vec![vec![number(2)?,number(3)?,number(1)?,number(2)?,number(2)?,number(2)?,number(2)?]]);
    assert_eq!(
        create(
            &f,
            &other,
            operation,
            "Rollback create",
            "atomic description"
        )
        .await?,
        healthy
    );
    f.close().await
}
