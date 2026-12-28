#![forbid(unsafe_code)]

use super::{
    ProviderRegistrationAttachment, ProviderRegistrationLaunch, ProviderRegistrationState,
    StartupReadCustody,
};
use collaboration_protocol::SessionRef;
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::{
    ProviderRegistrationCreator, ProviderSessionBinding, StoredHarness, StoredSessionKind,
};

use crate::registration_fixture::{PARENT_ID, parent, session_ref};

#[test]
fn delayed_snapshot_excludes_live_launches_from_crash_recovery() {
    let target = |name: &str| -> SessionRef {
        serde_json::from_value(serde_json::json!({
            "endpoint":{"endpointId":"claude-local", "serviceId":"019abcde-f001-7a23-8b45-6789abcdef20"},
            "sessionId": name,
        })).unwrap()
    };
    let launched = ProviderRegistrationState::Launched {
        attachment: ProviderRegistrationAttachment {
            machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
            organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
            enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
            workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
        },
        launch: ProviderRegistrationLaunch {
            central_grant_origin: false,
            agent_program: StoredHarness::Claude,
            session_kind: StoredSessionKind::Ordinary {},
            creator: ProviderRegistrationCreator::RouterOperator,
        },
    };
    let custody = StartupReadCustody::default();
    let prior = (target("prior-launch"), launched.clone());
    let live = target("live-launch");
    let mut rows = vec![prior.clone(), (live.clone(), launched)];

    custody.note_live_launch(&live);
    assert!(!custody.allows(&live));
    custody.install(&mut rows);

    assert_eq!(rows, [prior]);
}

#[tokio::test]
async fn startup_custody_install_and_validation_publish_distinct_scope_changes() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProviderOperationStore::open(&root.path().join("provider-operations.sqlite"))
        .await
        .unwrap();
    let custody = StartupReadCustody::default();
    custody.attach_notifier(store.restrict_registered_reads(|_, _| false));
    let mut scope = store.subscribe_read_scope_changes();
    let commits = store.subscribe_commits();
    let registered = parent();
    let unrelated = session_ref("other");
    let sibling = session_ref("sibling");
    let attachment = ProviderRegistrationAttachment {
        machine_id: "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap(),
        organization_id: "019abcde-f001-7a23-8b45-6789abcdef22".parse().unwrap(),
        enrollment_id: "019abcde-f001-7a23-8b45-6789abcdef23".parse().unwrap(),
        workspace_id: "019abcde-f001-7a23-8b45-6789abcdef24".parse().unwrap(),
    };
    let registered_row = |id: &str| ProviderRegistrationState::Registered {
        attachment: attachment.clone(),
        binding: ProviderSessionBinding::new(id.parse().unwrap()),
    };
    let mut rows = vec![
        (registered.clone(), registered_row(PARENT_ID)),
        (
            sibling.clone(),
            registered_row(crate::registration_fixture::CHILD_ID),
        ),
    ];
    let before = *scope.borrow();

    custody.checked(&registered);
    assert!(!scope.has_changed().unwrap());
    assert!(!custody.allows(&unrelated));

    custody.install(&mut rows);
    assert!(
        scope.has_changed().unwrap(),
        "startup snapshot install did not notify"
    );
    assert_eq!(*scope.borrow_and_update(), before + 1);
    assert!(custody.allows(&unrelated));
    assert!(!custody.allows(&registered));

    custody.checked(&unrelated);
    assert!(!scope.has_changed().unwrap());
    assert!(!custody.allows(&registered));

    custody.checked(&registered);
    assert!(
        scope.has_changed().unwrap(),
        "successful validation did not notify"
    );
    assert_eq!(*scope.borrow_and_update(), before + 2);
    assert!(custody.allows(&registered));
    assert!(!custody.allows(&sibling));

    custody.checked(&registered);
    assert!(!scope.has_changed().unwrap());
    let replacement = store.restrict_registered_reads(|_, _| true);
    scope.borrow_and_update();
    custody.attach_notifier(replacement);
    assert!(
        scope.has_changed().unwrap(),
        "late attachment must signal loaded custody"
    );
    scope.borrow_and_update();
    custody.checked(&sibling);
    assert!(scope.has_changed().unwrap());
    assert!(custody.allows(&sibling));
    assert!(!commits.has_changed().unwrap());
}
