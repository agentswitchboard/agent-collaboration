//! What the managed-workspace journey checks after each start: a refusal leaves no
//! session behind, and an accepted start is registered in the expected workspace on
//! both the Mac and Central. Also the one fixture-row seed it uses.
use super::*;

#[derive(Deserialize)]
struct ProviderReceipt {
    sessions: Vec<ProviderLaunchReceipt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderLaunchReceipt {
    session_id: String,
}

pub(super) async fn assert_refused(
    host: &HostConversationFixture,
    root: &Path,
    central: &ObjectStorage,
    authority: ProviderStartAuthority,
    expected_message: &str,
) {
    let wait = submit_start(host, root, authority).await;
    let refusal = host.supervisor.wait(wait).await.unwrap_err();
    assert_eq!(refusal.kind, ConversationOperationFailureKind::Unavailable);
    assert_eq!(refusal.stage, ConversationOperationFailureStage::Settlement);
    assert_eq!(refusal.effect, ProviderOperationEffect::Applied);
    assert_eq!(String::from(refusal.message), expected_message);
    assert!(refusal.target.is_none());

    let receipt: ProviderReceipt =
        serde_json::from_slice(&std::fs::read(root.join("provider.json")).unwrap()).unwrap();
    let session = &receipt.sessions.last().unwrap().session_id;
    let target = SessionRef {
        endpoint: host.binding.endpoint.clone(),
        session_id: SessionId::try_from(session.clone()).unwrap(),
    };
    assert!(host.supervisor.owner_session_snapshot(&target).is_none());
    let mut store = host.store.lock().await;
    assert!(matches!(
        store.provider_registration_state(&target).await.unwrap(),
        Some(ProviderRegistrationState::Ended {
            ending: ProviderSessionEnding::Unbound,
            ..
        })
    ));
    assert!(store.session_record(&target).await.unwrap().is_none());
    drop(store);
    assert!(central.read(Statement {
        sql: "SELECT central_session_id FROM actor_machine_sessions WHERE current_agent_session_id=?",
        args: vec![SqlValue::Text(session.clone())],
    }).await.unwrap().rows.is_empty());
}

pub(super) async fn assert_registered_workspace(
    host: &HostConversationFixture,
    target: &SessionRef,
    workspace: &WorkspaceId,
) -> ProviderSessionBinding {
    let registration = host
        .store
        .lock()
        .await
        .provider_registration_state(target)
        .await
        .unwrap();
    let Some(ProviderRegistrationState::Registered {
        attachment,
        binding,
    }) = registration
    else {
        panic!("expected the registered binding for {target:?}")
    };
    assert_eq!(&attachment.workspace_id, workspace);
    binding
}

pub(super) async fn assert_central_workspace(
    host: &ObjectStorage,
    binding: &ProviderSessionBinding,
    workspace: &WorkspaceId,
    parent: Option<&ProviderSessionBinding>,
) {
    let row = host.read(Statement {
        sql: "SELECT s.workspace_id,s.session_state,s.session_kind,d.parent_session_id
            FROM actor_machine_sessions s LEFT JOIN actor_delegates d ON d.delegate_session_id=s.central_session_id
            WHERE s.central_session_id=?",
        args: vec![SqlValue::Text(binding.central_session_id.to_string())],
    }).await.unwrap();
    let (kind, parent) = parent.map_or(("ordinary", SqlValue::Null), |binding| {
        (
            "delegate",
            SqlValue::Text(binding.central_session_id.to_string()),
        )
    });
    assert_eq!(
        row.rows,
        vec![vec![
            SqlValue::Text(workspace.to_string()),
            SqlValue::Text("active".to_owned()),
            SqlValue::Text(kind.to_owned()),
            parent,
        ]]
    );
}

pub(super) async fn seed_fixture_row(host: &ObjectStorage, sql: &'static str, values: &[&str]) {
    let batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql,
                args: values
                    .iter()
                    .map(|value| SqlValue::Text((*value).to_owned()))
                    .collect(),
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    let outcome = host.run_batch(batch).await.unwrap();
    assert!(
        matches!(outcome, BatchOutcome::Applied { .. }),
        "{outcome:?}"
    );
}
