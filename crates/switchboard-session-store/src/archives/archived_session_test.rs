use super::*;
use crate::write_fixture::{WriteCase, WriteKind};
use switchboard_session_store_contracts::ProviderSessionBinding;

#[tokio::test]
async fn archive_listing_requires_a_unique_readable_permanent_ending_with_generation() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let key = |i: u32| format!("019abcde-f001-7a23-8b45-{i:012x}");
    let attachment = ProviderRegistrationAttachment {
        machine_id: key(1).parse().unwrap(),
        organization_id: key(2).parse().unwrap(),
        enrollment_id: key(3).parse().unwrap(),
        workspace_id: key(4).parse().unwrap(),
    };
    for (index, name) in [
        "good",
        "enrollment",
        "given-up",
        "revoked",
        "machine",
        "missing",
        "ambiguous",
        "corrupt",
        "hidden",
    ]
    .into_iter()
    .enumerate()
    {
        let index = u32::try_from(index).unwrap();
        let target = SessionRef {
            endpoint: collaboration_protocol::EndpointRef {
                service_id: key(5).try_into().unwrap(),
                endpoint_id: "claude-local".to_owned().try_into().unwrap(),
            },
            session_id: name.to_owned().try_into().unwrap(),
        };
        let central_session_id = key(index + 10).parse().unwrap();
        let binding = ProviderSessionBinding::new(central_session_id);
        WriteCase::prepare(
            &mut store,
            WriteKind::SettleRegistration,
            index,
            target.clone(),
            attachment.clone(),
            binding.clone(),
        )
        .await;
        let central_session_id = binding.central_session_id;
        if name != "missing" {
            store
                .save_attachment_generation(
                    &target,
                    &attachment,
                    &central_session_id,
                    7_u64.try_into().unwrap(),
                    30,
                )
                .await
                .unwrap();
        }
        let ending = if name == "enrollment" {
            ProviderSessionEnding::EnrollmentEnded { central_session_id }
        } else {
            let cause = match name {
                "given-up" => StoredEndCause::GivenUp {},
                "revoked" => StoredEndCause::Revoked {},
                "machine" => StoredEndCause::MachineRevoked {},
                _ => StoredEndCause::EndedForGood {},
            };
            ProviderSessionEnding::Settled {
                central_session_id,
                settlement: StoredSessionSettlement::Ended {
                    cause,
                    time: "2026-12-24T11:20:00.000Z".to_owned().try_into().unwrap(),
                },
            }
        };
        assert!(
            store
                .settle_provider_registration(&target, &attachment, &ending, 40)
                .await
                .unwrap()
        );
        if name == "ambiguous" {
            // Current writes refuse this legacy collision. Reproduce the stored pair directly.
            let duplicate = sqlx::query(
                "INSERT INTO provider_session_records(
                target_service_id,target_endpoint_id,target_session_id,working_directory,
                requested_policy_json,created_by_json,approver_json,updated_at_ms)
                SELECT target_service_id,'codex-local',target_session_id,working_directory,
                requested_policy_json,created_by_json,approver_json,updated_at_ms
                FROM provider_session_records WHERE target_session_id='ambiguous'",
            )
            .execute(store.connection_mut().await.unwrap())
            .await
            .unwrap();
            assert_eq!(duplicate.rows_affected(), 1);
        }
    }
    assert_eq!(sqlx::query("UPDATE provider_session_records SET central_settlement_json='broken' WHERE target_session_id='corrupt'")
        .execute(store.connection_mut().await.unwrap()).await.unwrap().rows_affected(),1);
    assert_eq!(store.list_archived_sessions().await.unwrap().len(), 2);
    store
        .restrict_registered_reads(|target, _| String::from(target.session_id.clone()) != "hidden");

    let archives = store.list_archived_sessions().await.unwrap();
    assert_eq!(archives.len(), 1);
    assert_eq!(String::from(archives[0].target.session_id.clone()), "good");
    assert_eq!(archives[0].attachment, attachment);
    assert_eq!(archives[0].generation.get(), 7);
}

#[tokio::test]
async fn archive_point_reads_use_the_target_index_after_a_full_snapshot() {
    use sqlx::Row;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("sessions.sqlite"))
        .await
        .unwrap();
    let attachment = ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
    };
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019abcde-f001-7a23-8b45-6789abcdef20","endpointId":"claude-local"},
        "sessionId":"zz-history"
    }))
    .unwrap();
    let binding =
        ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef25".parse().unwrap());
    WriteCase::prepare(
        &mut store,
        WriteKind::SettleRegistration,
        1,
        target.clone(),
        attachment.clone(),
        binding.clone(),
    )
    .await;
    store
        .save_attachment_generation(
            &target,
            &attachment,
            &binding.central_session_id,
            7_u64.try_into().unwrap(),
            30,
        )
        .await
        .unwrap();
    let ending = ProviderSessionEnding::Settled {
        central_session_id: binding.central_session_id.clone(),
        settlement: StoredSessionSettlement::Ended {
            cause: StoredEndCause::EndedForGood {},
            time: "2026-12-24T11:20:00.000Z".to_owned().try_into().unwrap(),
        },
    };
    assert!(
        store
            .settle_provider_registration(&target, &attachment, &ending, 40)
            .await
            .unwrap()
    );
    let plan = sqlx::query(concat!(
        "EXPLAIN QUERY PLAN ",
        include_str!("../queries/archives/archived_sessions.sql")
    ))
    .fetch_all(store.connection_mut().await.unwrap())
    .await
    .unwrap();
    let details: Vec<String> = plan.iter().map(|row| row.get("detail")).collect();
    eprintln!("archive snapshot: {details:?}");
    assert!(details.iter().any(
        |line| line.starts_with("SEARCH other ") && line.contains("provider_session_target_id")
    ));
    let mut samples = Vec::new();
    for (start, count) in [(1, 100), (101, 5000)] {
        sqlx::query("WITH RECURSIVE ids(i) AS (VALUES(?) UNION ALL SELECT i+1 FROM ids WHERE i<?)
            INSERT INTO provider_session_records(target_service_id,target_endpoint_id,target_session_id,
                working_directory,requested_policy_json,created_by_json,approver_json,updated_at_ms,
                registration_phase,registration_attachment_json)
            SELECT target_service_id,target_endpoint_id,'other-'||i,working_directory,requested_policy_json,
                created_by_json,approver_json,updated_at_ms,'ended',registration_attachment_json
            FROM ids CROSS JOIN provider_session_records WHERE target_session_id='zz-history'")
            .bind(start).bind(count).execute(store.connection_mut().await.unwrap()).await.unwrap();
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
        let snapshot = store.list_archived_sessions().await.unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].target, target);
        let full = steps.swap(0, Ordering::Relaxed);
        let archive = store
            .archived_session(&"zz-history".parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(archive.target, target);
        let hit = steps.swap(0, Ordering::Relaxed);
        assert!(
            store
                .archived_session(&"zz-missing".parse().unwrap())
                .await
                .unwrap()
                .is_none()
        );
        let miss = steps.swap(0, Ordering::Relaxed);
        store
            .connection_mut()
            .await
            .unwrap()
            .lock_handle()
            .await
            .unwrap()
            .remove_progress_handler();
        eprintln!("rows={count} archive VM steps snapshot={full}, hit={hit}, miss={miss}");
        samples.push([hit, miss]);
    }
    for (before, after) in samples[0].into_iter().zip(samples[1]) {
        assert!(before > 0 && after > 0 && after < 2 * before, "{samples:?}");
    }
}
