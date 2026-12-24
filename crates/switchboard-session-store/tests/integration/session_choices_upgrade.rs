//! Reopen the last released store with managed sessions and a prompt in flight.
use std::path::Path;

use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderBindingIdentity, ProviderOperationEffect,
    ProviderOperationKind, ProviderOperationStage, ProviderReconciliationState,
    ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use serde_json::json;
use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ConfirmedSessionChoice, ProviderOperationRecord, ProviderRegistrationAttachment,
    ProviderRegistrationCreator, ProviderRegistrationLaunch, ProviderRegistrationState,
    ProviderSessionBinding, ProviderSessionEnding, ProviderSessionRecord,
    ProviderSessionResumeInputs, StoredEndCause, StoredHarness, StoredSessionKind,
    StoredSessionSettlement, StoredSessionTime, StoredUncertainOperation,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const SERVICE: &str = "019abcde-f001-7a23-8b45-6789abcdef20";

#[expect(
    clippy::panic_in_result_fn,
    reason = "The old store must end at the released migration before opening it with current code."
)]
async fn write_released_store(path: &Path) -> TestResult {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await?;
    let released = Migrator::with_migrations(
        sqlx::migrate!("./migrations")
            .iter()
            .filter(|step| step.version <= 202612230001)
            .cloned()
            .collect(),
    );
    released.run(&mut db).await?;
    let last: i64 = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations WHERE success")
        .fetch_one(&mut db)
        .await?;
    assert_eq!(last, 202612230001);
    // Literal v0.1.254 registration and operation encodings, independent of current serializers.
    sqlx::query(r#"INSERT INTO provider_session_records (
        target_service_id,target_endpoint_id,target_session_id,working_directory,
        requested_policy_json,created_by_json,approver_json,updated_at_ms,
        requested_mode,work_roots_json,scratch_folder,registration_phase,
        registration_attachment_json,registration_launch_json,central_session_id,central_settlement_json
    ) VALUES
        (?1,'claude-local','active-session','/work/project',?2,?3,?4,20,
         'auto','["/work/project","/work/shared"]','/work/scratch','registered',
         ?5,NULL,'019abcde-f001-7a23-8b45-6789abcdef25',NULL),
        (?1,'claude-local','pending-session','/work/project',?2,?3,?4,30,
         NULL,NULL,NULL,'launched',?5,
         '{"agent_program":"claude","session_kind":{"kind":"ordinary"},"creator":{"kind":"router_operator"}}',
         NULL,NULL),
        (?1,'claude-local','finished-session','/work/project',?2,?3,?4,40,
         NULL,NULL,NULL,'ended',?5,NULL,'019abcde-f001-7a23-8b45-6789abcdef26',
         '{"state":"ended","cause":{"kind":"endedForGood"},"time":"2026-12-03T11:20:00.000Z"}')"#)
        .bind(SERVICE)
        .bind(r#"{"access":"write-restricted"}"#)
        .bind(r#"{"humanId":"creator"}"#)
        .bind(r#"{"humanId":"approver"}"#)
        .bind(r#"{"machine_id":"019abcde-f001-7a23-8b45-6789abcdef21",
                  "organization_id":"019abcde-f001-7a23-8b45-6789abcdef22",
                  "enrollment_id":"019abcde-f001-7a23-8b45-6789abcdef23",
                  "workspace_id":"019abcde-f001-7a23-8b45-6789abcdef24"}"#)
        .execute(&mut db).await?;
    sqlx::query(r#"INSERT INTO provider_operations (
        operation_id,operation_kind,binding_json,target_service_id,target_endpoint_id,target_session_id,
        stage,effect,reconciliation_state,admitted_at_ms,dispatched_at_ms,updated_at_ms
    ) VALUES ('019abcde-f001-7a23-8b45-6789abcdef27','conversationPrompt',
        '{"kind":"externalProvider","binding":{
            "endpoint":{"endpointId":"claude-local","serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
            "bindingId":"released-binding",
            "runtime":{"provider":"claudeCode","runtimeName":"fixture","runtimeVersion":"2.4.1"},
            "transport":"stdioAcp",
            "generation":{"serviceEpoch":"019abcde-f001-7a23-8b45-6789abcdef28","generation":7},
            "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}]
        }}',?,'claude-local','active-session','mayHaveDispatched','unknown','unresolved',41,42,42)"#)
        .bind(SERVICE).execute(&mut db).await?;
    db.close().await?;
    Ok(())
}

fn target(session: &str) -> TestResult<SessionRef> {
    Ok(serde_json::from_value(json!({
        "endpoint":{"endpointId":"claude-local","serviceId":SERVICE},
        "sessionId":session,
    }))?)
}

fn registered_session() -> TestResult<ProviderSessionRecord> {
    Ok(ProviderSessionRecord {
        target: target("active-session")?,
        antigravity_account_id: None,
        working_directory: "/work/project".to_owned().try_into()?,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: serde_json::from_value(json!({"humanId":"creator"}))?,
        approver: serde_json::from_value(json!({"humanId":"approver"}))?,
        updated_at_ms: 20,
        resume: ProviderSessionResumeInputs {
            requested_model: None,
            requested_effort: None,
            requested_mode: Some("auto".into()),
            work_roots: Some(vec![
                "/work/project".to_owned().try_into()?,
                "/work/shared".to_owned().try_into()?,
            ]),
            scratch_folder: Some("/work/scratch".to_owned().try_into()?),
        },
    })
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Show the exact registration or visibility that changed on reopen."
)]
async fn assert_registrations(
    store: &mut ProviderOperationStore,
    expected: &ProviderSessionRecord,
) -> TestResult {
    let attachment = ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse()?,
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22"
            .to_owned()
            .try_into()?,
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23"
            .to_owned()
            .try_into()?,
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse()?,
    };
    let launched = target("pending-session")?;
    let ended = target("finished-session")?;
    assert_eq!(
        store.provider_registration_state(&expected.target).await?,
        Some(ProviderRegistrationState::Registered {
            attachment: attachment.clone(),
            binding: ProviderSessionBinding::new("019abcde-f001-7a23-8b45-6789abcdef25".parse()?),
        })
    );
    assert_eq!(
        store.provider_registration_state(&launched).await?,
        Some(ProviderRegistrationState::Launched {
            attachment: attachment.clone(),
            launch: ProviderRegistrationLaunch {
                agent_program: StoredHarness::Claude,
                session_kind: StoredSessionKind::Ordinary {},
                creator: ProviderRegistrationCreator::RouterOperator,
            },
        })
    );
    assert_eq!(
        store.provider_registration_state(&ended).await?,
        Some(ProviderRegistrationState::Ended {
            attachment,
            ending: ProviderSessionEnding::Settled {
                central_session_id: "019abcde-f001-7a23-8b45-6789abcdef26".parse()?,
                settlement: StoredSessionSettlement::Ended {
                    cause: StoredEndCause::EndedForGood {},
                    time: StoredSessionTime::try_from("2026-12-03T11:20:00.000Z".to_owned())?,
                },
            },
        })
    );
    assert_eq!(store.session_record(&launched).await?, None);
    assert_eq!(store.session_record(&ended).await?, None);
    assert_eq!(
        store.session_record(&expected.target).await?.as_ref(),
        Some(expected)
    );
    assert_eq!(
        store.list_sessions(&expected.target.endpoint).await?,
        std::slice::from_ref(expected)
    );
    Ok(())
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "Compare the full saved prompt and its recovery projection."
)]
async fn assert_uncertain_prompt(store: &mut ProviderOperationStore) -> TestResult {
    let operation = OperationId::try_from("019abcde-f001-7a23-8b45-6789abcdef27".to_owned())?;
    let session = target("active-session")?;
    let binding: ProviderBindingIdentity = serde_json::from_value(json!({
        "endpoint": {"endpointId":"claude-local","serviceId":SERVICE},
        "bindingId":"released-binding",
        "runtime":{"provider":"claudeCode","runtimeName":"fixture","runtimeVersion":"2.4.1"},
        "transport":"stdioAcp",
        "generation":{"serviceEpoch":"019abcde-f001-7a23-8b45-6789abcdef28","generation":7},
        "capabilities":[{"name":"prompt","status":"supported","evidence":"advertised"}],
    }))?;
    assert_eq!(
        store.stored_uncertain_operations(&binding).await?,
        vec![StoredUncertainOperation {
            antigravity_account_id: None,
            operation: operation.clone(),
            kind: ProviderOperationKind::ConversationPrompt,
            stage: ProviderOperationStage::MayHaveDispatched,
            target: Some(session.clone()),
        }]
    );
    assert_eq!(
        store.inspect(&operation).await?,
        Some(ProviderOperationRecord {
            antigravity_account_id: None,
            operation_id: operation,
            operation_kind: ProviderOperationKind::ConversationPrompt,
            binding: ConversationBindingIdentity::ExternalProvider { binding },
            target: Some(session),
            stage: ProviderOperationStage::MayHaveDispatched,
            effect: ProviderOperationEffect::Unknown,
            reconciliation_state: ProviderReconciliationState::Unresolved,
            admitted_at_ms: 41,
            dispatched_at_ms: Some(42),
            terminal_at_ms: None,
            terminal_stop_reason: None,
            updated_at_ms: 42,
        })
    );
    Ok(())
}

#[tokio::test]
async fn upgrading_from_0_1_254_keeps_resume_settings_and_unresolved_prompts_when_saving_model_and_effort()
-> TestResult {
    let root = tempfile::tempdir()?;
    let path = root.path().join("provider-operations.sqlite");
    write_released_store(&path).await?;
    let mut expected = registered_session()?;
    let mut store = ProviderOperationStore::open(&path).await?;
    assert_registrations(&mut store, &expected).await?;
    assert_uncertain_prompt(&mut store).await?;

    store
        .record_session_choice(
            &expected.target,
            ConfirmedSessionChoice::Model("sonnet".into()),
            51,
        )
        .await?;
    store
        .record_session_choice(
            &expected.target,
            ConfirmedSessionChoice::Effort("high".into()),
            52,
        )
        .await?;
    store.close().await?;

    expected.resume.requested_model = Some("sonnet".into());
    expected.resume.requested_effort = Some("high".into());
    expected.updated_at_ms = 52;
    let mut reopened = ProviderOperationStore::open(&path).await?;
    assert_registrations(&mut reopened, &expected).await?;
    assert_uncertain_prompt(&mut reopened).await?;
    reopened.close().await?;
    Ok(())
}
