//! The reference tree tracks parents and workspaces independently of the session service.
use super::super::central_create_grant_fencing::grant_request;
use super::*;
use fleet_actor_identity::{
    ApprovalChainSession, CentralCreateGrantAuthority, GrantedSessionKind as Kind,
    PendingCreateGrantBinding, PendingRemoteCreateGrants, RegisteredSessionState as Standing,
    RemoteControlAction as Action, RemoteControlDecision as Control,
    RemoteCreateAuthorizationRefusal as Refusal, RemoteSessionDenial,
};
use fleet_identity_protocol::{
    AttachmentGeneration, EndSessionTarget, HarnessKind, RegisterMode, RegisterSessionRefusal,
    RemoteSessionAccess, RouterEndCause, SessionCreateGrant, SessionKind, SessionStartExecution,
};
use reach_test_support::ReachTracker;
use std::{collections::BTreeMap, sync::Arc};

const LABELS: &[&str] = &[
    "ordinary local",
    "ordinary remote",
    "delegate",
    "grandchild",
    "too deep",
    "helper ordinary",
    "cross start",
    "cross list",
    "cross stage",
    "cross prompt",
    "cross report",
    "cross control",
    "grant mismatch",
    "starter close",
    "starter reopen",
    "other close",
    "other reopen",
    "independent ordinary",
    "closed report",
    "foreign report",
];

struct ModelRow {
    workspace: u16,
    parent: Option<CentralSessionId>,
    creator: Option<CentralSessionId>,
    closed: bool,
}
type Tree = BTreeMap<CentralSessionId, ModelRow>;

fn depth(tree: &Tree, id: &CentralSessionId) -> usize {
    let mut count = 0;
    let mut current = id;
    while let Some(parent) = tree[current].parent.as_ref() {
        current = parent;
        count += 1;
    }
    count
}

#[test]
fn generated_remote_authority_preserves_the_reference_tree() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = ReachTracker::new(LABELS);
    hegel::Hegel::new(|case: hegel::TestCase| {
        use hegel::generators as gs;
        let other = case.draw(gs::integers::<u16>().min_value(850).max_value(999));
        let seed = case.draw(gs::integers::<u8>().min_value(1).max_value(240));
        let flipped = case.draw(gs::booleans());
        runtime.block_on(history(other, seed, flipped, &mut reached));
    })
    .settings(hegel::Settings::new().test_cases(16))
    .run();
    println!("{reached:?}");
    reached.assert_all_reached();
}

async fn history(other: u16, seed: u8, flipped: bool, reached: &mut ReachTracker) {
    let mut store = SessionStoreFixture::new().await;
    let first = store.capture_connection(0).await;
    let (starter, secret) = registered(
        store
            .apply(Operation::Register(register("starter")), 0)
            .await
            .unwrap(),
    );
    let mut local = delegate("local", &starter, &secret, Some(workspace(WORKSPACE)));
    local.session_kind = SessionKind::Ordinary {};
    let (independent, independent_secret) =
        registered(store.apply(Operation::Register(local), 1).await.unwrap());
    let mut tree = Tree::new();
    tree.insert(
        starter.clone(),
        ModelRow {
            workspace: WORKSPACE,
            parent: None,
            creator: None,
            closed: false,
        },
    );
    tree.insert(
        independent.clone(),
        ModelRow {
            workspace: WORKSPACE,
            parent: None,
            creator: Some(starter.clone()),
            closed: false,
        },
    );
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions WHERE session_kind='ordinary'")
            .await,
        2
    );
    reached.mark("ordinary local");
    let machine: MachineId = id(31).parse().unwrap();
    let enrollment: EnrollmentId = id(32).try_into().unwrap();
    store.add_machine(&machine, &enrollment, 33).await;
    store.allow(&machine, WORKSPACE).await;
    store.add_workspace(other, "active").await;
    store.allow(&machine, other).await;
    store.caller = SessionLookupScope {
        machine_id: machine.clone(),
        enrollment_id: enrollment,
    };
    let second = store.capture_connection(0).await;
    let mut foreign = register("foreign");
    foreign.workspace_id = Some(workspace(other));
    let (outside, _) = registered(store.apply(Operation::Register(foreign), 2).await.unwrap());
    tree.insert(
        outside.clone(),
        ModelRow {
            workspace: other,
            parent: None,
            creator: None,
            closed: false,
        },
    );
    let mut db = store.open().await;
    let mut ids = HeldIds(500);
    let mut context = Context {
        now: time(10),
        ids: &mut ids,
    };
    let proof = presented(&secret);
    let address = SessionRef {
        machine_id: machine.clone(),
        session_id: "foreign".parse().unwrap(),
    };
    {
        let mut loan = SqliteTransaction {
            connection: &mut db,
            organization: &store.organization,
            reads: store.reads.clone(),
        };
        let mut service = SessionService::in_transaction(&mut loan);
        assert_ne!(tree[&outside].workspace, tree[&starter].workspace);
        let ws = Some(workspace(other));
        assert_eq!(
            service
                .authorize_parent_remote_create(
                    &first,
                    &starter,
                    &proof,
                    &machine,
                    ws.clone(),
                    Kind::Ordinary,
                    &mut context
                )
                .await
                .unwrap(),
            Err(Refusal::CrossWorkspaceDelegateDenied)
        );
        reached.mark("cross start");
        assert_eq!(
            service
                .authorize_workspace_listing(&first, &starter, &proof, ws.as_ref(), &mut context)
                .await
                .unwrap(),
            Err(RemoteSessionDenial::CrossWorkspaceDenied)
        );
        reached.mark("cross list");
        // Staging and prompt submission share the same authority in the dispatcher.
        for label in ["cross stage", "cross prompt"] {
            assert_eq!(
                service
                    .authorize_prompt_target(&first, &starter, &proof, &address, &mut context)
                    .await
                    .unwrap(),
                Err(RemoteSessionDenial::CrossWorkspaceDenied)
            );
            reached.mark(label);
        }
        assert_eq!(
            service
                .authorize_prompt_report(&second, &address, &starter)
                .await
                .unwrap(),
            Err(RemoteSessionDenial::CrossWorkspaceDenied)
        );
        reached.mark("cross report");
        assert_eq!(
            service
                .authorize_prompt_report(&first, &address, &starter)
                .await
                .unwrap(),
            Err(RemoteSessionDenial::NotAuthorized)
        );
        reached.mark("foreign report");
        assert_eq!(
            service
                .control_remote_session(
                    &first,
                    &starter,
                    &proof,
                    &address,
                    Action::Close,
                    &mut context
                )
                .await
                .unwrap(),
            Control::CrossWorkspaceDenied
        );
        reached.mark("cross control");
    }
    assert_eq!(
        store
            .count("SELECT COUNT(*) FROM actor_machine_sessions")
            .await,
        3
    );
    let mut actors = vec![(starter.clone(), secret)];
    let grants = Arc::new(PendingRemoteCreateGrants::new());
    for (index, (label, caller, requested)) in [
        ("ordinary remote", 0, Kind::Ordinary),
        ("delegate", 0, Kind::Delegate),
        ("grandchild", 2, Kind::Delegate),
        ("too deep", 3, Kind::Delegate),
        (
            "helper ordinary",
            if flipped { 2 } else { 3 },
            Kind::Ordinary,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let (actor, actor_secret) = &actors[caller];
        let from = if caller == 0 || caller == 3 {
            &first
        } else {
            &second
        };
        let to = if caller == 2 { &first } else { &second };
        let auth = {
            let mut loan = SqliteTransaction {
                connection: &mut db,
                organization: &store.organization,
                reads: store.reads.clone(),
            };
            SessionService::in_transaction(&mut loan)
                .authorize_parent_remote_create(
                    from,
                    actor,
                    &presented(actor_secret),
                    to.machine_id(),
                    None,
                    requested,
                    &mut context,
                )
                .await
                .unwrap()
        };
        let level = depth(&tree, actor);
        if level == 2 || (requested == Kind::Ordinary && level != 0) {
            assert_eq!(auth, Err(Refusal::CreatorNotAllowed));
            assert_eq!(
                store
                    .count("SELECT COUNT(*) FROM actor_machine_sessions")
                    .await,
                i64::try_from(tree.len()).expect("bounded model")
            );
            reached.mark(label);
            continue;
        }
        let auth = auth.unwrap();
        let grant = SessionCreateGrant::from_bytes(&[seed + u8::try_from(index).unwrap(); 32]);
        let _guard = grants.register(
            &grant,
            PendingCreateGrantBinding {
                execution: SessionStartExecution::new(
                    "op-1".into(),
                    "auto".into(),
                    RemoteSessionAccess::WorkspaceWrite,
                )
                .unwrap(),
                organization_id: store.organization.clone(),
                target_machine_id: to.machine_id().clone(),
                target_enrollment_id: to.enrollment_id().clone(),
                workspace_id: workspace(WORKSPACE),
                agent_program: HarnessKind::Claude,
                authority: CentralCreateGrantAuthority::ParentSession {
                    requested_kind: requested,
                    parent_central_session_id: actor.clone(),
                    parent_attachment: auth.parent_attachment,
                },
                now: time(10),
                expires_at: time(60_000),
            },
        );
        let kind = |delegate| {
            if delegate {
                SessionKind::Delegate {
                    parent: actor.clone(),
                }
            } else {
                SessionKind::Ordinary {}
            }
        };
        let request = |delegate| {
            grant_request(
                label,
                workspace(WORKSPACE),
                HarnessKind::Claude,
                kind(delegate),
                grant.clone(),
                RegisterMode::Initial {},
            )
        };
        let rejected = store
            .register_with_grants_on(
                to,
                request(requested != Kind::Delegate),
                11,
                grants.as_ref(),
            )
            .await
            .unwrap();
        assert_eq!(
            rejected,
            SessionCallOutcome::Answered(RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::CreatorNotAllowed {}
            })
        );
        assert_eq!(
            store
                .count("SELECT COUNT(*) FROM actor_machine_sessions")
                .await,
            i64::try_from(tree.len()).expect("bounded model")
        );
        reached.mark("grant mismatch");
        let reply = store
            .register_with_grants_on(
                to,
                request(requested == Kind::Delegate),
                12,
                grants.as_ref(),
            )
            .await
            .unwrap();
        let (child, child_secret) = registered(Receipt::Register(reply));
        tree.insert(
            child.clone(),
            ModelRow {
                workspace: WORKSPACE,
                parent: (requested == Kind::Delegate).then(|| actor.clone()),
                creator: Some(actor.clone()),
                closed: false,
            },
        );
        assert_eq!(
            store
                .count("SELECT COUNT(*) FROM actor_machine_sessions")
                .await,
            i64::try_from(tree.len()).expect("bounded model")
        );
        let mut loan = SqliteTransaction {
            connection: &mut db,
            organization: &store.organization,
            reads: store.reads.clone(),
        };
        let ApprovalChainSession::Live { parent, .. } = SessionService::in_transaction(&mut loan)
            .approval_chain_fact(&child)
            .await
            .unwrap()
        else {
            panic!("new session must be live")
        };
        assert_eq!(parent, tree[&child].parent);
        actors.push((child, child_secret));
        reached.mark(label);
    }
    let ordinary = &actors[1].0;
    let target = SessionRef {
        machine_id: machine,
        session_id: "ordinary remote".parse().unwrap(),
    };
    for (action, verb) in [(Action::Close, "close"), (Action::Reopen, "reopen")] {
        for (caller, credential) in [
            (&independent, presented(&independent_secret)),
            (&starter, proof.clone()),
        ] {
            let mut loan = SqliteTransaction {
                connection: &mut db,
                organization: &store.organization,
                reads: store.reads.clone(),
            };
            let mut service = SessionService::in_transaction(&mut loan);
            let result = service
                .control_remote_session(&first, caller, &credential, &target, action, &mut context)
                .await
                .unwrap();
            let allowed = tree[ordinary].creator.as_ref() == Some(caller);
            if allowed {
                assert!(matches!(result,Control::Saved{ref session_id,..} if session_id==ordinary));
                tree.get_mut(ordinary).unwrap().closed = action == Action::Close;
            } else {
                assert_eq!(result, Control::NotAuthorized);
            }
            let row = service
                .lookup_registered_session_by_id(&store.organization, ordinary)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                matches!(row.state, Standing::Closed { .. }),
                tree[ordinary].closed
            );
            reached.mark(match (allowed, verb) {
                (true, "close") => "starter close",
                (true, _) => "starter reopen",
                (false, "close") => "other close",
                (false, _) => "other reopen",
            });
            if allowed && action == Action::Close {
                let dest = service
                    .authorize_prompt_report(&second, &target, &starter)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(dest.session_id, starter);
                reached.mark("closed report");
            }
        }
    }
    store.caller = SessionLookupScope {
        machine_id: first.machine_id().clone(),
        enrollment_id: first.enrollment_id().clone(),
    };
    store
        .apply(
            Operation::End(EndFleetSession {
                target: EndSessionTarget::CentralId {
                    session_id: starter.clone(),
                    attachment_generation: AttachmentGeneration::INITIAL,
                },
                cause: RouterEndCause::EndedForGood {},
            }),
            20,
        )
        .await
        .unwrap();
    let mut loan = SqliteTransaction {
        connection: &mut db,
        organization: &store.organization,
        reads: store.reads.clone(),
    };
    let mut service = SessionService::in_transaction(&mut loan);
    assert!(matches!(
        service.approval_chain_fact(&starter).await.unwrap(),
        ApprovalChainSession::Ended { .. }
    ));
    assert!(matches!(
        service.approval_chain_fact(ordinary).await.unwrap(),
        ApprovalChainSession::Live { parent: None, .. }
    ));
    reached.mark("independent ordinary");
}
