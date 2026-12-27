//! A start that fails blocks nobody (T-0254). The agent is a process that answers as Cursor
//! 2026.12.15 does.
use super::deferred_uncertainty_admission_tests::wait_for_operation;
use super::*;
use crate::external_provider_runtime::acp_scripted_fixture::{launch_fixture_agent, manual_clock};
use switchboard_harness_controller::external_provider_supervisor::provider_operation_failure::restore_operation_failure;

struct Rig {
    root: tempfile::TempDir,
    store: Arc<Mutex<ProviderOperationStore>>,
    supervisor: ExternalProviderSupervisor,
}

impl Rig {
    async fn start(store: ProviderOperationStore, behaviour: Option<&str>) -> Self {
        let root = tempfile::tempdir().expect("a folder");
        let wire = root.path().join("wire.json").display().to_string();
        let mut arguments = vec!["reactive".to_owned(), wire];
        arguments.extend(behaviour.map(str::to_owned));
        let runtime = ExternalProviderRuntime::initialize(
            launch_fixture_agent("cursor-settings-agent.ts", arguments),
            Arc::new(acp_provider_adapters::CursorAcpBehavior),
            manual_clock(),
        )
        .await
        .expect("the program starts");
        let store = Arc::new(Mutex::new(store));
        let supervisor = ExternalProviderSupervisor::new(
            vec![runtime.into_binding(binding())],
            Arc::clone(&store),
            manual_clock(),
        )
        .expect("supervisor");
        Self {
            root,
            store,
            supervisor,
        }
    }

    async fn create(
        &self,
    ) -> (
        OperationId,
        Result<ConversationOperationSettlement, ConversationOperationFailure>,
    ) {
        let operation = OperationId::generate();
        let folder = self.root.path().display().to_string();
        let started = self
            .supervisor
            .create(ConversationCreateRequest {
                operation_id: operation.clone(),
                endpoint: endpoint(),
                generation: None,
                working_directory: ProviderWorkingDirectory::try_from(folder).expect("a folder"),
                created_by: requester().into(),
                approver: requester().into(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                settings: Some(collaboration_protocol::ProviderRequestedSettings {
                    mode: Some("agent".to_owned()),
                    ..Default::default()
                }),
                work_roots: Vec::new(),
                target_machine_id: None,
                full_access_approval_id: None,
            })
            .await;
        if let Err(refused) = started {
            return (operation, Err(refused));
        }
        let waited = self
            .supervisor
            .wait(wait_for_operation(operation.clone()))
            .await;
        let result = waited.map(|waited| match waited.output {
            ConversationOperationWaitOutput::Available { settlement } => settlement,
            other => panic!("the start did not settle: {other:?}"),
        });
        (operation, result)
    }
}

async fn empty_store(root: &tempfile::TempDir) -> ProviderOperationStore {
    ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("store")
}

#[tokio::test]
async fn cursors_refusal_of_a_folder_says_what_to_do_and_the_next_start_works() {
    let root = tempfile::tempdir().expect("store folder");
    let rig = Rig::start(empty_store(&root).await, Some("refuse-untrusted-folder")).await;

    let (first, refused) = rig.create().await;
    let refused = refused.expect_err("Cursor does not trust the folder");
    assert_eq!(refused.effect, ProviderOperationEffect::None);
    assert_eq!(refused.provider_code, Some(-32600));
    let message = String::from(refused.message);
    assert!(
        message.starts_with("Cursor does not trust this folder yet. Open it once in Cursor's own"),
        "{message}"
    );
    let folder = rig.root.path().display().to_string();
    assert!(!message.contains(&folder), "{message}");

    let row = rig.store.lock().await.inspect(&first).await.unwrap();
    let row = row.expect("the refused start is recorded");
    assert_eq!(row.stage, ProviderOperationStage::Terminal);
    assert_eq!(row.effect, ProviderOperationEffect::None);

    let (_, second) = rig.create().await;
    assert!(
        matches!(second, Ok(ConversationOperationSettlement::Created { .. })),
        "{second:?}"
    );
    rig.supervisor.shutdown().await.unwrap();
}

/// The program answered and gave no session, whatever its code.
#[tokio::test]
async fn an_answered_refusal_of_a_start_is_final_and_keeps_the_programs_text_private() {
    for code in [-32600, -32603, -32800, -32042] {
        let root = tempfile::tempdir().expect("store folder");
        let rig = Rig::start(
            empty_store(&root).await,
            Some(&format!("refuse-first-start{code}")),
        )
        .await;
        let (_, refused) = rig.create().await;
        let refused = refused.expect_err("refused");
        assert_eq!(refused.effect, ProviderOperationEffect::None, "{code}");
        assert_eq!(refused.provider_code, Some(code.into()));
        assert!(
            !String::from(refused.message).contains("private provider text"),
            "{code}"
        );
        let (_, second) = rig.create().await;
        assert!(second.is_ok(), "{code}: {second:?}");
        rig.supervisor.shutdown().await.unwrap();
    }
}

/// As 0.1.257 left it: an unknown start of this very run of the program, before and after
/// the reconcile that it advised.
#[tokio::test]
async fn an_unknown_start_that_an_older_version_stored_blocks_nothing() {
    for reconciliation in [
        ProviderReconciliationState::Unresolved,
        ProviderReconciliationState::NotReconcilable,
    ] {
        let root = tempfile::tempdir().expect("store folder");
        let mut store = empty_store(&root).await;
        let old = OperationId::generate();
        store
            .admit(ProviderOperationAdmission {
                operation_id: old.clone(),
                operation_kind: ProviderOperationKind::ConversationCreate,
                binding: ConversationBindingIdentity::ExternalProvider { binding: binding() },
                admitted_at_ms: 1,
            })
            .await
            .unwrap();
        store.mark_may_have_dispatched(&old, 2).await.unwrap();
        store
            .record_terminal(
                &old,
                ProviderOperationEffect::Unknown,
                reconciliation,
                None,
                3,
            )
            .await
            .unwrap();
        let before = store.inspect(&old).await.unwrap();
        store.close().await.unwrap();

        let rig = Rig::start(empty_store(&root).await, None).await;
        let (_, next) = rig.create().await;
        assert!(next.is_ok(), "{reconciliation:?}: {next:?}");
        // What happened then stays on record.
        assert_eq!(rig.store.lock().await.inspect(&old).await.unwrap(), before);
        rig.supervisor.shutdown().await.unwrap();
    }
}

/// Cursor makes the same check when it restores a session.
#[tokio::test]
async fn a_restore_in_an_untrusted_folder_says_what_to_do_too() {
    let root = tempfile::tempdir().expect("a folder");
    let wire = root.path().join("wire.json").display().to_string();
    let runtime = ExternalProviderRuntime::initialize(
        launch_fixture_agent(
            "cursor-settings-agent.ts",
            vec![
                "reactive".to_owned(),
                wire,
                "refuse-untrusted-folder".to_owned(),
            ],
        ),
        Arc::new(acp_provider_adapters::CursorAcpBehavior),
        manual_clock(),
    )
    .await
    .expect("the program starts");
    let error = runtime
        .load_session("stored-session".to_owned(), root.path().to_owned())
        .await
        .err()
        .expect("Cursor does not trust the folder");
    let wire = error.coded_wire_failure().expect("a coded refusal");
    let target = SessionRef {
        endpoint: endpoint(),
        session_id: SessionId::try_from("stored-session".to_owned()).expect("session"),
    };
    let failure = restore_operation_failure(OperationId::generate(), target, wire);
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    assert_eq!(failure.provider_code, Some(-32600));
    let message = String::from(failure.message);
    assert!(
        message.starts_with("Cursor does not trust this folder yet."),
        "{message}"
    );
    runtime.shutdown().await;
}
