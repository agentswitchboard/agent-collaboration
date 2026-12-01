//! Who may register which session in which workspace: R5's creator order,
//! the delegate rules, explicit workspaces (R48) and delegate overrides (R49).
use fleet_actor_identity::SessionAvailability;
use fleet_identity_protocol::{
    EndFleetSession, EndSessionTarget, EnrollmentId, PresentedSessionSecret,
    RegisterFleetSessionReply, RegisterSessionRefusal, RouterEndCause, SessionCreator, SessionKind,
};
use workspace_ids::CentralSessionId;

use super::fixtures::{
    Operation, Receipt, SessionStoreFixture, WORKSPACE, answered_register, delegate, id, presented,
    register, registered, secret, workspace,
};

fn refused(reason: RegisterSessionRefusal) -> Receipt {
    answered_register(RegisterFleetSessionReply::Refused { reason })
}

async fn sessions_stored(store: &SessionStoreFixture) -> i64 {
    store
        .count("SELECT COUNT(*) FROM actor_machine_sessions")
        .await
}

async fn stored_workspace(store: &SessionStoreFixture, session: &CentralSessionId) -> String {
    let mut connection = store.open().await;
    let value: String = sqlx::query_scalar(
        "SELECT workspace_id FROM actor_machine_sessions WHERE central_session_id=?",
    )
    .bind(session.as_str())
    .fetch_one(&mut connection)
    .await
    .unwrap();
    value
}

#[tokio::test]
async fn an_ordinary_session_needs_an_existing_active_workspace_its_machine_may_use() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    store.add_workspace(801, "archived").await;
    store.add_workspace(802, "archiving").await;
    store.add_workspace(803, "active").await;
    let machine = store.caller.machine_id.clone();
    store.allow(&machine, 801).await;
    store.allow(&machine, 802).await;
    let cases = [
        (None, RegisterSessionRefusal::WorkspaceRequired {}),
        (Some(899), RegisterSessionRefusal::WorkspaceNotFound {}),
        (Some(801), RegisterSessionRefusal::WorkspaceNotActive {}),
        (Some(802), RegisterSessionRefusal::WorkspaceNotActive {}),
        (Some(803), RegisterSessionRefusal::WorkspaceNotAllowed {}),
    ];

    for (index, (named, reason)) in (0_i64..).zip(cases) {
        // Act
        let mut request = register("agent-a");
        request.workspace_id = named.map(workspace);
        let answer = store
            .apply(Operation::Register(request), index)
            .await
            .unwrap();

        // Assert
        assert_eq!(answer, refused(reason), "{named:?}");
    }
    assert_eq!(sessions_stored(&store).await, 0);
    let (session, _) = registered(
        store
            .apply(Operation::Register(register("agent-a")), 9)
            .await
            .unwrap(),
    );
    assert_eq!(
        stored_workspace(&store, &session).await,
        workspace(WORKSPACE).as_str()
    );
}

#[tokio::test]
async fn a_delegate_inherits_its_parents_workspace_and_crosses_only_into_a_collaborating_one() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (parent, parent_secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    store.add_workspace(801, "active").await;
    let machine = store.caller.machine_id.clone();
    let into_other = |agent: &str| {
        Operation::Register(delegate(
            agent,
            &parent,
            &parent_secret,
            Some(workspace(801)),
        ))
    };

    // Act
    let inherited = registered(
        store
            .apply(
                Operation::Register(delegate("inherits", &parent, &parent_secret, None)),
                1,
            )
            .await
            .unwrap(),
    )
    .0;
    let same_named = registered(
        store
            .apply(
                Operation::Register(delegate(
                    "names-parent-workspace",
                    &parent,
                    &parent_secret,
                    Some(workspace(WORKSPACE)),
                )),
                2,
            )
            .await
            .unwrap(),
    )
    .0;
    let not_allowed = store.apply(into_other("crosses-1"), 3).await.unwrap();
    store.allow(&machine, 801).await;
    let no_collaboration = store.apply(into_other("crosses-2"), 4).await.unwrap();
    store.collaborate(WORKSPACE, 801, "ended").await;
    let ended_collaboration = store.apply(into_other("crosses-3"), 5).await.unwrap();
    store.collaborate(WORKSPACE, 801, "active").await;
    let crossed = registered(store.apply(into_other("crosses-4"), 6).await.unwrap()).0;

    // Assert
    for session in [&inherited, &same_named] {
        assert_eq!(
            stored_workspace(&store, session).await,
            workspace(WORKSPACE).as_str()
        );
    }
    assert_eq!(
        not_allowed,
        refused(RegisterSessionRefusal::WorkspaceNotAllowed {})
    );
    for answer in [no_collaboration, ended_collaboration] {
        assert_eq!(
            answer,
            refused(RegisterSessionRefusal::WorkspaceCollaborationRequired {})
        );
    }
    assert_eq!(
        stored_workspace(&store, &crossed).await,
        workspace(801).as_str()
    );
}

#[tokio::test]
async fn creators_are_answered_in_r5_order_and_only_a_parent_asks_for_its_delegate() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    let (parent, parent_secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    let (other, other_secret) = registered(
        store
            .apply(Operation::Register(register("other")), 0)
            .await
            .unwrap(),
    );
    let (child, child_secret) = registered(
        store
            .apply(
                Operation::Register(delegate("child", &parent, &parent_secret, None)),
                1,
            )
            .await
            .unwrap(),
    );
    let (ended, ended_secret) = registered(
        store
            .apply(Operation::Register(register("ended")), 1)
            .await
            .unwrap(),
    );
    store
        .apply(
            Operation::End(EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: ended.clone(),
                },
                cause: RouterEndCause::EndedForGood {},
            }),
            2,
        )
        .await
        .unwrap();
    let as_session = |session: &CentralSessionId, shown: PresentedSessionSecret| {
        let mut request = register("asked");
        request.creator = SessionCreator::Session {
            session_id: session.clone(),
            presented: shown,
        };
        request
    };
    let mut no_secret = as_session(&parent, PresentedSessionSecret::Nothing {});
    no_secret.session_kind = SessionKind::Delegate {
        parent: parent.clone(),
    };
    let unknown = as_session(&id(990).parse().unwrap(), presented(&secret(1)));
    let ended_creator = as_session(&ended, presented(&ended_secret));
    let wrong_secret = as_session(&parent, presented(&other_secret));
    let delegate_creator = as_session(&child, presented(&child_secret));
    let mut operator_delegate = register("asked");
    operator_delegate.session_kind = SessionKind::Delegate {
        parent: parent.clone(),
    };
    let mut for_another_parent = as_session(&other, presented(&other_secret));
    for_another_parent.session_kind = SessionKind::Delegate {
        parent: parent.clone(),
    };
    let cases = [
        (no_secret, RegisterFleetSessionReply::NoSecret {}),
        (unknown, RegisterFleetSessionReply::NoSuchSession {}),
        (ended_creator, RegisterFleetSessionReply::SessionEnded {}),
        (wrong_secret, RegisterFleetSessionReply::WrongSecret {}),
        (
            delegate_creator,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::CreatorNotAllowed {},
            },
        ),
        (
            operator_delegate,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::ParentNotValid {},
            },
        ),
        (
            for_another_parent,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::ParentNotValid {},
            },
        ),
    ];
    let stored_before = sessions_stored(&store).await;

    for (request, expected) in cases {
        // Act
        let answer = store.apply(Operation::Register(request), 3).await.unwrap();

        // Assert
        assert_eq!(answer, answered_register(expected));
    }
    assert_eq!(sessions_stored(&store).await, stored_before);
}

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
        refused(RegisterSessionRefusal::WorkspaceNotAllowed {})
    );
    store.allow(&machine, WORKSPACE).await;
    assert!(
        store
            .authenticate(&link, &in_withdrawn, &presented(&withdrawn_secret), 6)
            .await
            .is_some()
    );
}
