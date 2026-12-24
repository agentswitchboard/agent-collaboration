use super::*;
use collaboration_protocol::{ProviderIdentity, ProviderRequestedPolicy, RouterAccess};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store_contracts::ConfirmedSessionChoice;

#[tokio::test]
async fn saved_choices_replace_stale_effort_and_use_bounded_point_queries() {
    let mut costs = Vec::new();
    for count in [100, 5000] {
        let temp = tempfile::tempdir().unwrap();
        let mut store = ProviderOperationStore::open(&temp.path().join("sessions.sqlite"))
            .await
            .unwrap();
        let key = |i: u32| format!("019abcde-f001-7a23-8b45-{i:012x}");
        let target = SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: key(1).try_into().unwrap(),
                endpoint_id: "codex-local".to_owned().try_into().unwrap(),
            },
            session_id: "late".to_owned().try_into().unwrap(),
        };
        let human = ProviderIdentity::try_human("fixture".into()).unwrap();
        let record = ProviderSessionRecord {
            target: target.clone(),
            antigravity_account_id: None,
            working_directory: "/fixture".to_owned().try_into().unwrap(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: human.clone(),
            approver: human,
            updated_at_ms: 1,
            resume: Default::default(),
        };

        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms)
            SELECT ?, 'codex-local','other-'||i,'/fixture',?,?,?,1 FROM ids")
            .bind(count).bind(key(1)).bind(serde_json::to_string(&record.requested_policy).unwrap()).bind(serde_json::to_string(&record.created_by).unwrap()).bind(serde_json::to_string(&record.approver).unwrap()).execute(&mut store.connection).await.unwrap();
        store.record_session(&record).await.unwrap();
        let mut missing = target.clone();
        missing.session_id = "missing".to_owned().try_into().unwrap();
        let steps = Arc::new(AtomicUsize::new(0));
        let counter = steps.clone();
        store
            .connection
            .lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                counter.fetch_add(1, Ordering::Relaxed);
                true
            });

        let mut work = Vec::new();
        for (session, hit) in [(&target, true), (&missing, false)] {
            for choice in [
                ConfirmedSessionChoice::Model("neon".into()),
                ConfirmedSessionChoice::Effort("low".into()),
            ] {
                let result = store.record_session_choice(session, choice, 2).await;
                if hit {
                    result.unwrap();
                } else {
                    assert!(matches!(result, Err(ProviderOperationStoreError::NotFound)));
                }
                work.push(steps.swap(0, Ordering::Relaxed));
            }
            let saved = store.session_record(session).await.unwrap();
            work.push(steps.swap(0, Ordering::Relaxed));
            assert_eq!(saved.is_some(), hit);
            if let Some(saved) = saved {
                assert_eq!(saved.resume.requested_model.as_deref(), Some("neon"));
                assert_eq!(saved.resume.requested_effort.as_deref(), Some("low"));
            }
        }
        store
            .connection
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        store
            .record_session_choice(&target, ConfirmedSessionChoice::Model("hydrogen".into()), 3)
            .await
            .unwrap();
        drop(store);
        let mut store = ProviderOperationStore::open(&temp.path().join("sessions.sqlite"))
            .await
            .unwrap();
        let saved = store.session_record(&target).await.unwrap().unwrap();
        assert_eq!(saved.resume.requested_model.as_deref(), Some("hydrogen"));
        assert_eq!(saved.resume.requested_effort, None);
        eprintln!("rows={count} VM steps [model,effort,reload] hit then miss = {work:?}");
        costs.push(work);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large > 0 && *large < 2 * small);
    }
}
