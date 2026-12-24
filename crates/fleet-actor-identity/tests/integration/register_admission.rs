//! Who may register which session in which workspace: R5's creator order,
//! the delegate rules, explicit workspaces (R48) and delegate confinement (R49).
use fleet_actor_identity::SessionAvailability;
use fleet_identity_protocol::{
    EndFleetSession, EndSessionTarget, EnrollmentId, PresentedSessionSecret,
    RegisterFleetSessionReply, RegisterMode, RegisterSessionRefusal, RouterEndCause,
    SessionCreator, SessionKind,
};
use workspace_ids::CentralSessionId;

use super::fixtures::{
    Operation, Receipt, SessionStoreFixture, WORKSPACE, answered_register, delegate, id, presented,
    register, registered, secret, workspace,
};

fn refused(reason: RegisterSessionRefusal) -> Receipt {
    answered_register(RegisterFleetSessionReply::Refused { reason })
}

#[test]
fn hegel_delegate_depth_uses_immutable_ancestry_and_rejects_corrupt_edges() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = [false; 2];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let ended = case.draw(gs::integers::<u8>().max_value(1));
        let suffix = case.draw(gs::integers::<u16>().min_value(100).max_value(999));
        runtime.block_on(check_delegate_ancestry(ended == 1, suffix));
        reached[usize::from(ended)] = true;
    })
    .settings(hegel::Settings::new().test_cases(24))
    .run();
    assert_eq!(reached, [true; 2]);
}

async fn check_delegate_ancestry(ended: bool, suffix: u16) {
    use fleet_identity_protocol::{
        CheckSessionStartEligibility, HarnessKind, RemoteSessionAccess, SessionStartEligibility,
        SessionStartExecution, StartAuthority,
    };
    let mut store = SessionStoreFixture::new().await;
    let connection = store.capture_connection(1_000).await;
    let (root, root_secret) = registered(
        store
            .apply(Operation::Register(register(&format!("root-{suffix}"))), 0)
            .await
            .unwrap(),
    );
    let (child, child_secret) = registered(
        store
            .apply(
                Operation::Register(delegate("child", &root, &root_secret, None)),
                1,
            )
            .await
            .unwrap(),
    );
    let proposal = |id: &CentralSessionId, presented| CheckSessionStartEligibility {
        execution: SessionStartExecution::new(
            "op-1".into(),
            "auto".into(),
            RemoteSessionAccess::WorkspaceWrite,
        )
        .unwrap(),
        workspace_id: workspace(WORKSPACE),
        agent_program: HarnessKind::Claude.into(),
        authority: StartAuthority::Session {
            session_id: id.clone(),
            presented,
        },
    };
    let root_start = proposal(&root, presented(&root_secret));
    assert!(matches!(
        store
            .start_eligibility(&connection, &root_start)
            .await
            .unwrap(),
        SessionStartEligibility::Eligible { .. }
    ));
    if ended {
        store
            .apply(super::lifecycle::end_by_id(&root), 2)
            .await
            .unwrap();
    }
    let child_start = proposal(&child, presented(&child_secret));
    assert!(matches!(
        store
            .start_eligibility(&connection, &child_start)
            .await
            .unwrap(),
        SessionStartEligibility::Eligible { .. }
    ));
    let (grandchild, proof) = registered(
        store
            .apply(
                Operation::Register(delegate("grandchild", &child, &child_secret, None)),
                3,
            )
            .await
            .unwrap(),
    );
    let nested_start = proposal(&grandchild, presented(&proof));
    assert_eq!(
        store
            .start_eligibility(&connection, &nested_start)
            .await
            .unwrap(),
        SessionStartEligibility::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );
    let mut db = store.open().await;
    for corrupt_parent in [&grandchild, &child] {
        sqlx::query(
            "UPDATE actor_machine_sessions SET creator_actor_id=? WHERE central_session_id=?",
        )
        .bind(corrupt_parent.as_str())
        .bind(child.as_str())
        .execute(&mut db)
        .await
        .unwrap();
        sqlx::query("UPDATE actor_delegates SET parent_session_id=? WHERE delegate_session_id=?")
            .bind(corrupt_parent.as_str())
            .bind(child.as_str())
            .execute(&mut db)
            .await
            .unwrap();
        assert!(matches!(
            store.checked_facts(&grandchild).await,
            Err(central_storage::StoreFailure::Corrupt { .. })
        ));
        assert!(matches!(
            store.start_eligibility(&connection, &nested_start).await,
            Err(central_storage::StoreFailure::Corrupt { .. })
        ));
    }
    sqlx::query("DELETE FROM actor_delegates WHERE delegate_session_id=?")
        .bind(child.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    assert!(matches!(
        store.start_eligibility(&connection, &child_start).await,
        Err(central_storage::StoreFailure::Corrupt { .. })
    ));
}

#[tokio::test]
async fn d136_parent_cannot_remove_the_workspace_constraint_by_asking_for_ordinary() {
    let mut store = SessionStoreFixture::new().await;
    let (parent, proof) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    store.add_workspace(801, "active").await;
    store.allow(&store.caller.machine_id.clone(), 801).await;
    for target in [WORKSPACE, 801] {
        let mut request = delegate("ordinary", &parent, &proof, Some(workspace(target)));
        request.session_kind = SessionKind::Ordinary {};
        let answer = store.apply(Operation::Register(request), 1).await.unwrap();
        assert_eq!(
            answer,
            refused(RegisterSessionRefusal::CreatorNotAllowed {})
        );
        assert_eq!(binding(&store, &parent).await, "unconfirmed");
        assert_eq!(sessions_stored(&store).await, 1);
    }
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
async fn a_delegate_inherits_its_parents_workspace_and_rejects_every_override() {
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
    store.collaborate(WORKSPACE, 801, "proposed").await;
    let proposed = store.apply(into_other("crosses-3"), 5).await.unwrap();
    store.collaborate(WORKSPACE, 801, "revoked").await;
    let revoked = store.apply(into_other("crosses-4"), 6).await.unwrap();
    store.collaborate(WORKSPACE, 801, "active").await;
    let crossed = store.apply(into_other("crosses-5"), 7).await.unwrap();
    store.withdraw(&machine, 801).await;
    let collaboration_only = store.apply(into_other("crosses-6"), 8).await.unwrap();

    // Assert
    for session in [&inherited, &same_named] {
        assert_eq!(
            stored_workspace(&store, session).await,
            workspace(WORKSPACE).as_str()
        );
    }
    for answer in [
        not_allowed,
        no_collaboration,
        proposed,
        revoked,
        crossed,
        collaboration_only,
    ] {
        assert_eq!(
            answer,
            refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {})
        );
    }
    assert_eq!(sessions_stored(&store).await, 3);
}

#[tokio::test]
async fn reverse_direction_refuses_before_reading_even_a_corrupt_collaboration() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    store.add_workspace(801, "active").await;
    let machine = store.caller.machine_id.clone();
    store.allow(&machine, 801).await;
    let mut in_801 = register("parent-in-801");
    in_801.workspace_id = Some(workspace(801));
    let (parent, parent_secret) =
        registered(store.apply(Operation::Register(in_801), 0).await.unwrap());
    let into_800 = |agent: &str| {
        Operation::Register(delegate(
            agent,
            &parent,
            &parent_secret,
            Some(workspace(WORKSPACE)),
        ))
    };

    // Act
    let without = store.apply(into_800("back-1"), 1).await.unwrap();
    store.collaborate(801, WORKSPACE, "active").await;
    let crossed = store.apply(into_800("back-2"), 2).await.unwrap();
    store.collaborate(801, WORKSPACE, "unrecognized").await;
    let corrupt = store.apply(into_800("back-3"), 3).await;

    // Assert
    for answer in [without, crossed, corrupt.unwrap()] {
        assert_eq!(
            answer,
            refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {})
        );
    }
    assert_eq!(binding(&store, &parent).await, "unconfirmed");
    assert_eq!(sessions_stored(&store).await, 1);
}

async fn binding(store: &SessionStoreFixture, session: &CentralSessionId) -> String {
    let mut connection = store.open().await;
    let value: String = sqlx::query_scalar(
        "SELECT secret_binding_state FROM actor_machine_sessions WHERE central_session_id=?",
    )
    .bind(session.as_str())
    .fetch_one(&mut connection)
    .await
    .unwrap();
    value
}

/// F9 and the no-change rule: a register that writes no new session leaves
/// its creator's secret unconfirmed, so the creator can still recover from a
/// crash; the register that writes its delegate confirms it in the same
/// transaction.
#[tokio::test]
async fn only_a_register_that_writes_its_session_confirms_the_creators_secret() {
    // Arrange
    let mut store = SessionStoreFixture::new().await;
    store.add_workspace(801, "active").await;
    let (parent, parent_secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    let (other, _) = registered(
        store
            .apply(Operation::Register(register("other")), 0)
            .await
            .unwrap(),
    );
    let as_parent = |agent: &str, workspace_id| {
        Operation::Register(delegate(agent, &parent, &parent_secret, workspace_id))
    };
    let mut for_other = delegate("for-other", &parent, &parent_secret, None);
    for_other.session_kind = SessionKind::Delegate {
        parent: other.clone(),
    };
    let refusals = [
        (
            Operation::Register(for_other),
            refused(RegisterSessionRefusal::ParentNotValid {}),
        ),
        (
            as_parent("unknown-workspace", Some(workspace(899))),
            refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {}),
        ),
        (
            as_parent("not-allowed", Some(workspace(801))),
            refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {}),
        ),
    ];

    // Act / Assert: each refusal leaves the creator unconfirmed.
    for (request, expected) in refusals {
        assert_eq!(store.apply(request, 1).await.unwrap(), expected);
        assert_eq!(binding(&store, &parent).await, "unconfirmed");
    }
    let machine = store.caller.machine_id.clone();
    store.allow(&machine, 801).await;
    assert_eq!(
        store
            .apply(as_parent("no-collaboration", Some(workspace(801))), 2)
            .await
            .unwrap(),
        refused(RegisterSessionRefusal::CrossWorkspaceDelegateDenied {})
    );
    assert_eq!(binding(&store, &parent).await, "unconfirmed");
    // An address that already names a live session, or one that has ended.
    store
        .apply(Operation::Register(register("taken")), 3)
        .await
        .unwrap();
    let (gone, _) = registered(
        store
            .apply(Operation::Register(register("gone")), 3)
            .await
            .unwrap(),
    );
    store
        .apply(
            Operation::End(EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: gone,
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            }),
            4,
        )
        .await
        .unwrap();
    for (agent, expected) in [
        ("taken", RegisterFleetSessionReply::AlreadyRegistered {}),
        ("gone", RegisterFleetSessionReply::AddressEnded {}),
    ] {
        assert_eq!(
            store.apply(as_parent(agent, None), 5).await.unwrap(),
            answered_register(expected)
        );
        assert_eq!(binding(&store, &parent).await, "unconfirmed");
    }
    // The creator still recovers from a crash: its unused secret rotates.
    let mut recovery = register("parent");
    recovery.mode = RegisterMode::CrashRecovery {};
    let (rotated, rotated_secret) =
        registered(store.apply(Operation::Register(recovery), 6).await.unwrap());
    assert_eq!(rotated, parent);
    assert_eq!(binding(&store, &parent).await, "unconfirmed");

    // The register that writes the delegate confirms the creator with it.
    let written = store
        .apply(
            Operation::Register(delegate("child", &parent, &rotated_secret, None)),
            7,
        )
        .await
        .unwrap();
    let (child, _) = registered(written);
    assert_eq!(binding(&store, &parent).await, "confirmed");
    assert_eq!(binding(&store, &child).await, "unconfirmed");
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
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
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
    let (grandchild, proof) = registered(
        store
            .apply(
                Operation::Register(delegate("grandchild", &child, &child_secret, None)),
                3,
            )
            .await
            .unwrap(),
    );
    let too_deep = delegate("great-grandchild", &grandchild, &proof, None);
    let mut wrong_parent = too_deep.clone();
    wrong_parent.session_kind = SessionKind::Delegate {
        parent: child.clone(),
    };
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
            too_deep,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::CreatorNotAllowed {},
            },
        ),
        (
            wrong_parent,
            RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::ParentNotValid {},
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
