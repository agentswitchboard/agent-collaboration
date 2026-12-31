use super::{Host, policy};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationLoadRequest, ConversationOperationFailureKind,
    ConversationOperationSettlement as Settlement, MessageDelivery, OperationId, SessionRef,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_session_store_contracts::ProviderSessionRecord;

async fn saved_record(host: &Host, target: &SessionRef) -> ProviderSessionRecord {
    host.store
        .lock()
        .await
        .session_record(target)
        .await
        .unwrap()
        .unwrap()
}

async fn unload(host: &Host, target: &SessionRef) {
    let close: OperationId = "01900000-0000-7000-8000-000000000221"
        .to_owned()
        .try_into()
        .unwrap();
    host.supervisor
        .close_with_authority(
            ConversationCloseRequest {
                operation_id: close.clone(),
                target: target.clone(),
                generation: None,
                requested_by: host.actor.clone(),
                approver: host.actor.clone(),
            },
            |_, _| async { Ok(()) },
        )
        .await
        .unwrap();
    assert!(matches!(
        host.settle(close).await.unwrap(),
        Settlement::Closed { .. }
    ));
}

async fn simulate_stale_proof_after_reset(host: &Host, target: &SessionRef) {
    // A real reset cleared the flag. Reintroduce a contradictory flag to
    // isolate the controller's independent check of the saved transcript ID.
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(host.root.path().join("sessions.sqlite")),
    )
    .await
    .unwrap();
    let updated = sqlx::query(
        "UPDATE provider_session_records SET empty_unprompted=1
         WHERE target_session_id=? AND provider_resume_session_id IS NOT NULL AND empty_unprompted=0",
    ).bind(String::from(target.session_id.clone())).execute(&mut db).await.unwrap();
    assert_eq!(updated.rows_affected(), 1);
    db.close().await.unwrap();
}

#[derive(Debug, Eq, PartialEq)]
enum History {
    Empty,
    Prompted,
    Reset,
    ResetWithStaleProof,
}

#[tokio::test]
async fn empty_claude_restore_retains_the_created_id_until_first_dispatch_or_reset() {
    use History::*;
    for history in [Empty, Prompted, Reset, ResetWithStaleProof] {
        let host = Host::start(false).await;
        let target = host.create().await;
        let created = saved_record(&host, &target).await;
        assert!(created.resume.empty_unprompted);
        let fork = host.supervisor.bounded_fork_record(created).unwrap();
        assert!(!fork.resume.empty_unprompted);
        if history == Prompted {
            let op = host
                .submit(&target, "hello", MessageDelivery::Auto)
                .await
                .unwrap();
            assert_eq!(host.completed(op).await, "done");
        }
        unload(&host, &target).await;
        if matches!(history, Reset | ResetWithStaleProof) {
            host.store
                .lock()
                .await
                .record_provider_resume_session_id(
                    &target,
                    &"01900000-0000-7000-8000-000000000223"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                    2,
                )
                .await
                .unwrap();
        }

        if history == ResetWithStaleProof {
            simulate_stale_proof_after_reset(&host, &target).await;
        }
        let saved = saved_record(&host, &target).await;
        assert_eq!(
            saved.resume.empty_unprompted,
            matches!(history, Empty | ResetWithStaleProof)
        );
        assert_eq!(
            saved.resume.provider_resume_session_id.is_some(),
            matches!(history, Reset | ResetWithStaleProof)
        );
        let load: OperationId = "01900000-0000-7000-8000-000000000222"
            .to_owned()
            .try_into()
            .unwrap();
        host.supervisor
            .load(ConversationLoadRequest {
                operation_id: load.clone(),
                target: target.clone(),
                generation: None,
                working_directory: "/empty-restore".to_owned().try_into().unwrap(),
                requested_by: host.actor.clone(),
                approver: host.actor.clone(),
                requested_policy: policy(),
            })
            .await
            .unwrap();
        let result = host.settle(load).await;
        if history == Empty {
            let Settlement::Loaded {
                target: restored,
                effective_settings,
            } = result.unwrap()
            else {
                panic!("expected a load")
            };
            assert_eq!(target, restored);
            assert_eq!(effective_settings.mode.as_deref(), Some("plan"));
            assert!(saved_record(&host, &target).await.resume.empty_unprompted);
            let op = host
                .submit(&target, "hello", MessageDelivery::Auto)
                .await
                .unwrap();
            assert_eq!(host.completed(op).await, "done");
            assert!(!saved_record(&host, &target).await.resume.empty_unprompted);
        } else {
            assert_eq!(
                result.unwrap_err().kind,
                ConversationOperationFailureKind::ProviderSessionNotFound,
                "{history:?}"
            );
        }

        host.supervisor.shutdown().await.unwrap();
    }
}
