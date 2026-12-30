use super::*;
#[tokio::test]
async fn a_creator_of_another_machine_is_no_such_session() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (parent, parent_secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    let other_machine = id(40).parse().unwrap();
    let other_enrollment = EnrollmentId::try_from(id(41)).unwrap();
    store
        .add_machine(&other_machine, &other_enrollment, 42)
        .await;
    store.allow(&other_machine, WORKSPACE).await;
    store.caller.machine_id = other_machine;
    store.caller.enrollment_id = other_enrollment;

    // Act
    let answer = store
        .apply(
            Operation::Register(delegate("child", &parent, &parent_secret, None)),
            1,
        )
        .await
        .unwrap();

    // Assert
    assert_eq!(
        answer,
        answered_register(RegisterFleetSessionReply::NoSuchSession {})
    );
}

/// R48, D85: withdrawing the machine's allowance for a workspace refuses its
/// sessions there at once, and only there.
#[tokio::test]
async fn a_withdrawn_workspace_refuses_its_sessions_and_new_delegates_but_not_another_workspace() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    store.add_workspace(801, "active").await;
    let machine = store.caller.machine_id.clone();
    store.allow(&machine, 801).await;
    let (in_withdrawn, withdrawn_secret) = registered(
        store
            .apply(Operation::Register(register("in-withdrawn")), 0)
            .await
            .unwrap(),
    );
    let mut elsewhere = register("elsewhere");
    elsewhere.workspace_id = Some(workspace(801));
    let (in_other, other_secret) = registered(
        store
            .apply(Operation::Register(elsewhere), 0)
            .await
            .unwrap(),
    );
    let link = store.capture_connection(1).await;

    // Act
    store.withdraw(&machine, WORKSPACE).await;
    let refused_call = store
        .authenticate(&link, &in_withdrawn, &presented(&withdrawn_secret), 2)
        .await;
    let live = store.checked_facts(&in_withdrawn).await.unwrap();
    let refused_delegate = store
        .apply(
            Operation::Register(delegate("child", &in_withdrawn, &withdrawn_secret, None)),
            3,
        )
        .await
        .unwrap();
    let other_call = store
        .authenticate(&link, &in_other, &presented(&other_secret), 4)
        .await;
    let delegate_into_withdrawn = store
        .apply(
            Operation::Register(delegate(
                "crosses-back",
                &in_other,
                &other_secret,
                Some(workspace(WORKSPACE)),
            )),
            5,
        )
        .await
        .unwrap();

    // Assert
    assert!(refused_call.is_none());
    assert_eq!(live, (false, SessionAvailability::Unavailable));
    assert_eq!(
        refused_delegate,
        refused(RegisterSessionRefusal::WorkspaceNotAllowed {})
    );
    assert!(other_call.is_some());
    assert_eq!(
        delegate_into_withdrawn,
        refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {})
    );
    store.allow(&machine, WORKSPACE).await;
    assert!(
        store
            .authenticate(&link, &in_withdrawn, &presented(&withdrawn_secret), 6)
            .await
            .is_some()
    );
}
