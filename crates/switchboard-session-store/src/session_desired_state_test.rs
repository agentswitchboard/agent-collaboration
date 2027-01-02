//! SQLITE-COST-01 at the public store operations, including transaction work.
use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};

const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";

async fn assert_plans(store: &mut ProviderOperationStore) {
    use sqlx::Row;
    for (statement, index) in [
        (
            "UPDATE provider_session_records
             SET empty_unprompted=0, provider_resume_session_id=?, updated_at_ms=MAX(updated_at_ms,?)
             WHERE target_service_id=? AND target_endpoint_id=? AND target_session_id=?
               AND (registration_phase IS NULL OR registration_phase='registered')",
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/record_prompt_dispatch.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/record_last_real_turn_ended_at.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/record_session_selection.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/record_provider_session.sql"),
            "provider_session_managed_agent_id",
        ),
        (
            include_str!("queries/settle_provider_session.sql"),
            "provider_session_managed_agent_id",
        ),
        (
            include_str!("queries/record_provider_launch.sql"),
            "provider_session_target_id",
        ),
        (
            include_str!("queries/session_desired_state_by_id.sql"),
            "provider_session_target_id",
        ),
        (
            include_str!("queries/session_state_for_target.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/read_desired_state_for_update.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/set_session_desired_state.sql"),
            "sqlite_autoindex_provider_session_records_1",
        ),
        (
            include_str!("queries/closed_provider_sessions.sql"),
            "provider_session_records_closed_by_enrollment",
        ),
        (
            include_str!("queries/unsettled_provider_registrations.sql"),
            "provider_session_records_unsettled",
        ),
        (
            include_str!("queries/list_provider_sessions.sql"),
            "provider_session_records_by_endpoint_updated",
        ),
    ] {
        let explanation = format!("EXPLAIN QUERY PLAN {statement}");
        let rows = sqlx::query(sqlx::AssertSqlSafe(explanation))
            .fetch_all(store.connection_mut().await.unwrap())
            .await
            .unwrap();
        let plan = rows
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>();
        eprintln!("{index} {statement} => {plan:?}");
        assert!(plan.iter().any(|detail| detail.contains(index)), "{plan:?}");
        // INSERT ... SELECT visits a single constant row. Unsettled enumerates its open-set index.
        assert!(
            plan.iter().all(|detail| !detail.contains("TEMP B-TREE")
                && (!detail.starts_with("SCAN ")
                    || (statement.starts_with("INSERT ") && detail == "SCAN CONSTANT ROW")
                    || detail.contains("provider_session_records_unsettled"))),
            "{plan:?}"
        );
    }
}

async fn measure_provider_work(count: i64) -> [usize; 22] {
    let temp = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&temp.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let owner = ProviderIdentity::try_human("fixture".into()).unwrap();
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":SERVICE,"endpointId":"claude-local"},"sessionId":"target"
    }))
    .unwrap();
    let record = ProviderSessionRecord {
        target: target.clone(),
        desired_state: SessionDesiredState::Open,
        antigravity_account_id: None,
        working_directory: "/fixture".to_owned().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: owner.clone(),
        approver: owner,
        updated_at_ms: 10,
        resume: Default::default(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Claude,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    let binding =
        ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap());
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    store
        .save_provider_registration(&target, &attachment, &binding, 10)
        .await
        .unwrap();

    // Vary finished history on a different endpoint, keeping the open set fixed.
    let seeded=sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
      INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,
      working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,registration_phase,registration_attachment_json)
      SELECT target_service_id,'codex-local','other-'||i,working_directory,requested_policy_json,
      created_by_json,approver_json,updated_at_ms,'ended',registration_attachment_json
      FROM ids CROSS JOIN provider_session_records WHERE target_session_id='target'")
      .bind(count).execute(store.connection_mut().await.unwrap()).await.unwrap();
    assert_eq!(seeded.rows_affected(), u64::try_from(count).unwrap());
    let mut folder_targets = Vec::new();
    for i in 0..200 {
        let mut distinct = record.clone();
        distinct.target.session_id = format!("folder-{i}").try_into().unwrap();
        distinct.target.endpoint.endpoint_id = "cursor-local".to_owned().try_into().unwrap();
        distinct.working_directory = format!("/fixture/{i}").try_into().unwrap();
        store.record_session(&distinct).await.unwrap();
        folder_targets.push(distinct.target);
    }
    assert_plans(&mut store).await;
    let steps = Arc::new(AtomicUsize::new(0));
    let counter = steps.clone();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .set_progress_handler(1, move || {
            counter.fetch_add(1, Ordering::Relaxed);
            true
        });
    let measured = || steps.swap(0, Ordering::Relaxed);
    assert_eq!(
        store
            .unsettled_provider_registrations()
            .await
            .unwrap()
            .len(),
        1
    );
    let unsettled = measured();
    assert_eq!(
        store.list_sessions(&target.endpoint).await.unwrap(),
        std::slice::from_ref(&record)
    );
    let list = measured();
    // Put the unrelated rows in the closed index under another enrollment.
    let changed=sqlx::query("UPDATE provider_session_records SET registration_phase='registered', desired_state='closed',closed_at_ms=10,
        central_session_id=printf('019abcde-f001-7a23-8b46-%012x',rowid),
        registration_attachment_json=json_set(registration_attachment_json,'$.enrollment_id','019abcde-f001-7a23-8b45-6789abcdef30')
        WHERE target_endpoint_id='codex-local'").execute(store.connection_mut().await.unwrap()).await.unwrap();
    assert_eq!(changed.rows_affected(), u64::try_from(count).unwrap());
    measured();
    let closed = SessionDesiredState::Closed { closed_at_ms: 11 };
    assert!(
        store
            .set_session_desired_state(&target, closed, 12)
            .await
            .unwrap()
    );
    let close = measured();
    assert_eq!(
        store
            .session_desired_state_by_id(&"target".parse().unwrap())
            .await
            .unwrap(),
        Some(closed)
    );
    let lookup = measured();
    assert_eq!(
        store.session_state_for_target(&target).await.unwrap(),
        Some((closed, 1))
    );
    let exact = measured();
    let absent = "unknown-target".parse().unwrap();
    assert_eq!(
        store.session_desired_state_by_id(&absent).await.unwrap(),
        None
    );
    let miss = measured();
    let mut unknown = target.clone();
    unknown.session_id = "unknown-target".to_owned().try_into().unwrap();
    assert_eq!(
        store.session_state_for_target(&unknown).await.unwrap(),
        None
    );
    let exact_miss = measured();
    assert!(store.session_record(&unknown).await.unwrap().is_none());
    let folder_miss = measured();
    for (i, distinct) in folder_targets.iter().enumerate() {
        let row = store.session_record(distinct).await.unwrap().unwrap();
        assert_eq!(String::from(row.working_directory), format!("/fixture/{i}"));
    }
    let folder_page = measured();
    assert!(
        !store
            .set_session_desired_state(&unknown, closed, 12)
            .await
            .unwrap()
    );
    let close_miss = measured();
    let rows = store
        .closed_provider_sessions(attachment.enrollment_id.as_str())
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].target, target);
    let catch_up = measured();
    assert!(
        store
            .set_session_desired_state(&target, SessionDesiredState::Open, 13)
            .await
            .unwrap()
    );
    let reopen = measured();
    let mut new_session = record;
    new_session.target.session_id = "new-session".to_owned().try_into().unwrap();
    let inner = collaboration_protocol::SessionId::try_from("new-transcript".to_owned()).unwrap();
    new_session.resume.provider_resume_session_id = Some(inner.clone());
    new_session.resume.requested_model = Some("sonnet".into());
    new_session.resume.requested_effort = Some("high".into());
    store.record_session(&new_session).await.unwrap();
    let create = measured();
    store
        .record_session_selection(&new_session.target, Some("haiku"), None, 14)
        .await
        .unwrap();
    let model = measured();
    let changed_model = store
        .session_record(&new_session.target)
        .await
        .unwrap()
        .unwrap();
    let read_selection = measured();
    assert_eq!(
        changed_model.resume.requested_model.as_deref(),
        Some("haiku")
    );
    assert_eq!(changed_model.resume.requested_effort, None);
    assert_eq!(
        changed_model.resume.provider_resume_session_id.as_ref(),
        Some(&inner)
    );
    store
        .record_session_selection(&new_session.target, None, Some("low"), 15)
        .await
        .unwrap();
    let effort = measured();

    let mut admission = crate::write_fixture::prompt_admission(&new_session.target, 1);
    admission.operation_kind = collaboration_protocol::ProviderOperationKind::ConversationLoad;
    let operation = admission.operation_id.clone();
    store
        .admit_with_target(admission, Some(&new_session.target), Some(2), None, || true)
        .await
        .unwrap()
        .unwrap();
    new_session.resume.requested_model = None;
    new_session.resume.requested_effort = None;
    new_session.resume.provider_resume_session_id = None;
    new_session.updated_at_ms = 16;
    measured();
    store
        .settle_session_operation(&operation, &new_session)
        .await
        .unwrap();
    let settle = measured();
    let resumed = store
        .session_record(&new_session.target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.resume.requested_model.as_deref(), Some("haiku"));
    assert_eq!(resumed.resume.requested_effort.as_deref(), Some("low"));
    assert_eq!(resumed.resume.provider_resume_session_id, Some(inner));

    new_session.target.session_id = "managed-launch".to_owned().try_into().unwrap();
    new_session.resume.requested_model = Some("sonnet".into());
    new_session.resume.requested_effort = Some("medium".into());
    measured();
    store
        .record_provider_launch(&new_session, &attachment, &launch)
        .await
        .unwrap();
    let managed_launch = measured();
    let mut empty = new_session.clone();
    empty.resume.empty_unprompted = true;
    empty.target.session_id = "direct-dispatch".to_owned().try_into().unwrap();
    store
        .record_provider_launch(&empty, &attachment, &launch)
        .await
        .unwrap();
    let direct = crate::write_fixture::prompt_admission(&empty.target, 11);
    let id = direct.operation_id.clone();
    store
        .admit_with_target(direct, Some(&empty.target), None, None, || true)
        .await
        .unwrap()
        .unwrap();
    measured();
    store.mark_may_have_dispatched(&id, 16).await.unwrap();
    let dispatch = measured();

    empty.target.session_id = "queued-dispatch".to_owned().try_into().unwrap();
    store
        .record_provider_launch(&empty, &attachment, &launch)
        .await
        .unwrap();
    let queued = crate::write_fixture::prompt_admission(&empty.target, 12);
    measured();
    store
        .admit_queued_prompt_at_dispatch(queued, &empty.target, 16)
        .await
        .unwrap();
    let queued_dispatch = measured();
    store
        .record_last_real_turn_ended_at(&target, 16)
        .await
        .unwrap();
    let turn_end = measured();
    store
        .record_provider_resume_session_id(
            &target,
            &"replacement".to_owned().try_into().unwrap(),
            14,
        )
        .await
        .unwrap();
    let save_resume = measured();
    store
        .connection_mut()
        .await
        .unwrap()
        .lock_handle()
        .await
        .unwrap()
        .remove_progress_handler();
    let managed_binding =
        ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef26".parse().unwrap());
    store
        .save_provider_registration(&new_session.target, &attachment, &managed_binding, 16)
        .await
        .unwrap();
    assert_eq!(
        store.session_record(&new_session.target).await.unwrap(),
        Some(new_session)
    );
    let results = [
        unsettled,
        list,
        close,
        lookup,
        exact,
        miss,
        exact_miss,
        close_miss,
        catch_up,
        reopen,
        folder_miss,
        folder_page,
        create,
        model,
        read_selection,
        effort,
        settle,
        managed_launch,
        save_resume,
        dispatch,
        queued_dispatch,
        turn_end,
    ];
    eprintln!(
        "provider rows={count} steps [unsettled,list,close,lookup,exact,miss,exact_miss,close_miss,catch_up,reopen,folder_miss,200_folder_reads,create,model,read_selection,effort,settle,managed_launch,save_resume,dispatch,queued_dispatch,turn_end] = {results:?}"
    );
    results
}

#[tokio::test]
async fn unrelated_history_and_other_enrollments_do_not_scale_provider_state_work() {
    let small = measure_provider_work(100).await;
    let large = measure_provider_work(5000).await;
    for (before, after) in small.into_iter().zip(large) {
        assert!(
            before > 0 && after > 0 && after < 2 * before,
            "100={small:?}, 5000={large:?}"
        );
    }
}
