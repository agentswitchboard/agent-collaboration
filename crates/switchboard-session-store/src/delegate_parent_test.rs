#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use collaboration_protocol::{ProviderRequestedPolicy, RouterAccess};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store_contracts::{
    ProviderRegistrationAttachment, ProviderRegistrationCreator, ProviderRegistrationLaunch,
    ProviderSessionBinding, ProviderSessionRecord, StoredHarness, StoredSessionKind,
};

#[tokio::test]
async fn delegate_resolution_work_is_independent_of_session_history() {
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
            desired_state: Default::default(),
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
        let attachment = ProviderRegistrationAttachment {
            machine_id: key(2).parse().unwrap(),
            organization_id: key(3).parse().unwrap(),
            enrollment_id: key(4).parse().unwrap(),
            workspace_id: key(5).parse().unwrap(),
        };
        let launch = ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Codex,
            session_kind: StoredSessionKind::Delegate {
                parent: key(6).parse().unwrap(),
            },
            creator: ProviderRegistrationCreator::Session {
                central_session_id: key(6).parse().unwrap(),
            },
        };
        let binding = ProviderSessionBinding::new(key(7).parse().unwrap());
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,registration_phase,registration_attachment_json,central_session_id)
            SELECT ?, 'codex-local','other-'||i,'/fixture',?,?,?,1,'registered',?,printf('019abcde-f002-7a23-8b45-%012x',i) FROM ids")
            .bind(count).bind(key(1)).bind(serde_json::to_string(&record.requested_policy).unwrap()).bind(serde_json::to_string(&record.created_by).unwrap()).bind(serde_json::to_string(&record.approver).unwrap()).bind(serde_json::to_string(&attachment).unwrap()).execute(store.connection_mut().await.unwrap()).await.unwrap();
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
        store
            .record_provider_launch(&record, &attachment, &launch)
            .await
            .unwrap();
        let insert = steps.swap(0, Ordering::Relaxed);
        store
            .save_provider_registration(&target, &attachment, &binding, 2)
            .await
            .unwrap();
        steps.store(0, Ordering::Relaxed);
        let mut work = vec![insert];
        for (central, hit) in [
            (binding.central_session_id.clone(), true),
            (key(9).parse().unwrap(), false),
        ] {
            assert!(
                store
                    .session_target(&central.as_str().parse().unwrap())
                    .await
                    .unwrap()
                    .is_none()
            );
            let actual = store
                .session_target_by_central_id(&central, &attachment.machine_id)
                .await
                .unwrap();
            assert_eq!(actual.as_ref(), hit.then_some(&target));
            if let Some(row) = actual {
                assert_eq!(
                    store.delegate_parent(&row).await.unwrap(),
                    Some(StoredDelegateParent::RemoteCentralSession(
                        key(6).parse().unwrap()
                    ))
                );
                assert_eq!(store.account_profile_pin(&row).await.unwrap(), None);
            }
            work.push(steps.swap(0, Ordering::Relaxed));
        }
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        eprintln!("rows={count} VM steps [launch, central hit + creator + pin, miss] = {work:?}");
        costs.push(work);
    }
    for (small, large) in costs[0].iter().zip(&costs[1]) {
        assert!(*small > 0 && *large > 0 && *large < 2 * small)
    }
}

#[tokio::test]
async fn ordinary_start_by_a_session_has_no_delegate_parent_after_registration_and_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("sessions.sqlite");
    let id = |n: u32| format!("019abcde-f001-7a23-8b45-{n:012x}");
    let target = SessionRef {
        endpoint: collaboration_protocol::EndpointRef {
            service_id: id(1).try_into().unwrap(),
            endpoint_id: "codex-local".to_owned().try_into().unwrap(),
        },
        session_id: "ordinary".to_owned().try_into().unwrap(),
    };
    let creator = ProviderIdentity::try_human(format!("central-session:{}", id(6))).unwrap();
    let record = ProviderSessionRecord {
        target: target.clone(),
        desired_state: Default::default(),
        antigravity_account_id: None,
        working_directory: "/fixture".to_owned().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: creator.clone(),
        approver: creator.clone(),
        updated_at_ms: 1,
        resume: Default::default(),
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: id(2).parse().unwrap(),
        organization_id: id(3).parse().unwrap(),
        enrollment_id: id(4).parse().unwrap(),
        workspace_id: id(5).parse().unwrap(),
    };
    let launch = ProviderRegistrationLaunch {
        central_grant_origin: false,
        agent_program: StoredHarness::Codex,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::Session {
            central_session_id: id(6).parse().unwrap(),
        },
    };
    let binding = ProviderSessionBinding::new(id(7).parse().unwrap());
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    store
        .record_provider_launch(&record, &attachment, &launch)
        .await
        .unwrap();
    store
        .save_provider_registration(&target, &attachment, &binding, 2)
        .await
        .unwrap();

    for reopened in [false, true] {
        if reopened {
            drop(store);
            store = ProviderOperationStore::open(&path).await.unwrap();
        }
        let row: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT registration_launch_json, parent_central_session_id FROM provider_session_records WHERE central_session_id=?",
        ).bind(id(7)).fetch_one(store.connection_mut().await.unwrap()).await.unwrap();
        assert_eq!(row, (None, None));
        assert_eq!(
            store.delegate_parent(&target).await.unwrap(),
            Some(StoredDelegateParent::Human {
                human_id: format!("central-session:{}", id(6)).try_into().unwrap()
            })
        );
    }
}
