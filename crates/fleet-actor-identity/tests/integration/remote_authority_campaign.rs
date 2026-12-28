//! Exercise authority on two enrolled Macs. Generate only from the model, never
//! from the service's replies. A mismatched registration leaves its grant live,
//! so other grants and controls can interleave before the matching registration.
use super::super::central_create_grant_fencing::grant_request;
use super::*;
use fleet_actor_identity::{
    ApprovalChainSession, CentralCreateGrantAuthority, GrantedSessionKind as Kind,
    PendingCreateGrantBinding, PendingCreateGrantGuard, PendingRemoteCreateGrants,
    RegisteredSessionState as Standing, RemoteControlAction as Action,
    RemoteControlDecision as Control, RemoteCreateAuthorizationRefusal as Refusal,
    RemoteSessionDenial as Denial,
};
use fleet_identity_protocol::{
    AttachmentGeneration, EndSessionTarget, HarnessKind, RegisterMode, RegisterSessionRefusal,
    RemoteSessionAccess, RouterEndCause, SessionCreateGrant, SessionKind, SessionStartExecution,
};
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use std::{collections::BTreeMap, sync::Arc};

#[path = "remote_authority_sequences.rs"]
mod sequences;
use Actor::{Grandchild, Helper, Local, Outside, Remote, Starter};
use sequences::{Actor, LABELS, ModelRow, State, Step, Tree, depth, draw_history};

#[test]
fn generated_remote_authority_preserves_the_reference_tree() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = ReachTracker::new(LABELS);
    let mut orders = std::collections::BTreeSet::new();
    let mut overlapping_grants = 0;
    hegel::Hegel::new(|case: hegel::TestCase| {
        let other = case.draw(gs::integers::<u16>().min_value(850).max_value(999));
        let seed = case.draw(gs::integers::<u8>().min_value(1).max_value(240));
        let parent = case.draw(gs::sampled_from(vec![Starter, Local]));
        let steps = draw_history(&case);
        case.note(&format!(
            "delegate creator {parent:?}, operations {steps:?}"
        ));
        runtime.block_on(async {
            let mut world = World::new(other).await;
            world.check_rows().await;
            reached.mark("ordinary local");
            for (index, step) in steps.iter().copied().enumerate() {
                let now = 10 + i64::try_from(index).unwrap();
                let label = world.execute(step, parent, seed, now).await;
                world.check_rows().await;
                reached.mark(label);
                if matches!(step, Step::Issue(_)) && world.pending.len() > 1 {
                    overlapping_grants += 1;
                }
            }
            assert!(world.pending.is_empty());
        });
        orders.insert(format!("{steps:?}"));
    })
    .settings(hegel::Settings::new().test_cases(16))
    .run();
    println!(
        "{} distinct operation sequences, {overlapping_grants} overlapping grants, {reached:?}",
        orders.len()
    );
    assert!(orders.len() > 1);
    reached.assert_all_reached();
}

struct Pending {
    creator: Actor,
    kind: Kind,
    grant: SessionCreateGrant,
    _guard: PendingCreateGrantGuard,
}

struct World {
    store: SessionStoreFixture,
    db: SqliteConnection,
    first: ValidatedMachineConnection,
    second: ValidatedMachineConnection,
    tree: Tree,
    grants: Arc<PendingRemoteCreateGrants>,
    pending: BTreeMap<Actor, Pending>,
    ids: HeldIds,
}

impl World {
    async fn new(other: u16) -> Self {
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
        let independent = registered(store.apply(Operation::Register(local), 1).await.unwrap());
        let machine = id(31).parse().unwrap();
        let enrollment = id(32).try_into().unwrap();
        store.add_machine(&machine, &enrollment, 33).await;
        store.allow(&machine, WORKSPACE).await;
        store.add_workspace(other, "active").await;
        store.allow(&machine, other).await;
        store.caller = SessionLookupScope {
            machine_id: machine,
            enrollment_id: enrollment,
        };
        let second = store.capture_connection(2).await;
        let mut foreign = register("foreign");
        foreign.workspace_id = Some(workspace(other));
        let outside = registered(store.apply(Operation::Register(foreign), 2).await.unwrap());
        let ordinary = |(id, secret), workspace, creator| ModelRow {
            id,
            secret,
            workspace,
            creator,
            parent: None,
            state: State::Active,
        };
        let tree = Tree::from([
            (Starter, ordinary((starter, secret), WORKSPACE, None)),
            (Local, ordinary(independent, WORKSPACE, Some(Starter))),
            (Outside, ordinary(outside, other, None)),
        ]);
        Self {
            db: store.open().await,
            store,
            first,
            second,
            tree,
            ids: HeldIds(500),
            grants: Arc::new(PendingRemoteCreateGrants::new()),
            pending: BTreeMap::new(),
        }
    }

    async fn check_rows(&mut self) {
        // Compare the whole tiny fixture after *every* step, including each
        // rejected write, before any other command can hide its effect.
        let rows = sqlx::query_as::<_, sequences::StoredRow>(
            "SELECT s.central_session_id,s.workspace_id,s.session_kind,s.session_state,s.creator_actor_id,d.parent_session_id
             FROM actor_machine_sessions s LEFT JOIN actor_delegates d ON d.delegate_session_id=s.central_session_id
             ORDER BY s.central_session_id",
        )
        .fetch_all(&mut self.db)
        .await
        .unwrap();
        assert_eq!(rows, sequences::expected_rows(&self.tree));
    }

    async fn execute(&mut self, step: Step, parent: Actor, seed: u8, at: i64) -> &'static str {
        match step {
            Step::Issue(child) => self.issue(child, parent, seed, at).await,
            Step::Register(child) => self.accept(child, at).await,
            Step::EndStarter => self.end_starter(at).await,
            Step::Control(caller, action) => self.control(caller, action, at).await,
            _ => self.probe(step, at).await,
        }
    }

    async fn issue(&mut self, child: Actor, parent: Actor, seed: u8, at: i64) -> &'static str {
        let (creator, kind, salt) = match child {
            Remote => (Starter, Kind::Ordinary, 1),
            Helper => (parent, Kind::Delegate, 2),
            Grandchild => (Helper, Kind::Delegate, 3),
            _ => panic!("not a remote start"),
        };
        let (from, to) = if creator == Helper {
            (&self.second, &self.first)
        } else {
            (&self.first, &self.second)
        };
        let actor = &self.tree[&creator];
        assert!(depth(&self.tree, creator) < 2);
        let mut loan = SqliteTransaction {
            connection: &mut self.db,
            organization: &self.store.organization,
            reads: self.store.reads.clone(),
        };
        let mut context = Context {
            now: time(at),
            ids: &mut self.ids,
        };
        let auth = SessionService::in_transaction(&mut loan)
            .authorize_parent_remote_create(
                from,
                &actor.id,
                &presented(&actor.secret),
                to.machine_id(),
                None,
                kind,
                &mut context,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(auth.resolved_workspace_id, workspace(actor.workspace));
        assert_eq!(&auth.target_enrollment_id, to.enrollment_id());
        let grant = SessionCreateGrant::from_bytes(&[seed + salt; 32]);
        let guard = self.grants.register(
            &grant,
            PendingCreateGrantBinding {
                execution: SessionStartExecution::new(
                    "op-1".into(),
                    "auto".into(),
                    RemoteSessionAccess::WorkspaceWrite,
                )
                .unwrap(),
                organization_id: self.store.organization.clone(),
                target_machine_id: to.machine_id().clone(),
                target_enrollment_id: to.enrollment_id().clone(),
                workspace_id: workspace(actor.workspace),
                agent_program: HarnessKind::Claude,
                authority: CentralCreateGrantAuthority::ParentSession {
                    requested_kind: kind,
                    parent_central_session_id: actor.id.clone(),
                    parent_attachment: auth.parent_attachment,
                },
                now: time(at),
                expires_at: time(60_000),
            },
        );
        let pending = Pending {
            creator,
            kind,
            grant,
            _guard: guard,
        };
        let wrong = pending.request(&self.tree, child, true);
        let rejected = self
            .store
            .register_with_grants_on(to, wrong, at, self.grants.as_ref())
            .await
            .unwrap();
        assert_eq!(
            rejected,
            SessionCallOutcome::Answered(RegisterFleetSessionReply::Refused {
                reason: RegisterSessionRefusal::CreatorNotAllowed {}
            })
        );
        assert!(self.pending.insert(child, pending).is_none());
        "grant mismatch"
    }

    async fn accept(&mut self, child: Actor, at: i64) -> &'static str {
        let pending = self.pending.remove(&child).unwrap();
        let to = if child == Grandchild {
            &self.first
        } else {
            &self.second
        };
        let request = pending.request(&self.tree, child, false);
        let response = self
            .store
            .register_with_grants_on(to, request, at, self.grants.as_ref())
            .await
            .unwrap();
        let (id, secret) = registered(Receipt::Register(response));
        let parent = (pending.kind == Kind::Delegate).then_some(pending.creator);
        let mut loan = SqliteTransaction {
            connection: &mut self.db,
            organization: &self.store.organization,
            reads: self.store.reads.clone(),
        };
        let ApprovalChainSession::Live { parent: actual, .. } =
            SessionService::in_transaction(&mut loan)
                .approval_chain_fact(&id)
                .await
                .unwrap()
        else {
            panic!("new session must be live")
        };
        assert_eq!(actual.as_ref(), parent.map(|actor| &self.tree[&actor].id));
        let row = ModelRow {
            id,
            secret,
            workspace: self.tree[&pending.creator].workspace,
            parent,
            creator: Some(pending.creator),
            state: State::Active,
        };
        assert!(self.tree.insert(child, row).is_none());
        match depth(&self.tree, child) {
            0 => "ordinary remote",
            1 => "delegate",
            2 => "grandchild",
            _ => panic!("unexpected registration depth"),
        }
    }

    async fn control(&mut self, caller: Actor, action: Action, at: i64) -> &'static str {
        let address = self.address_for_remote();
        let mut loan = SqliteTransaction {
            connection: &mut self.db,
            organization: &self.store.organization,
            reads: self.store.reads.clone(),
        };
        let mut service = SessionService::in_transaction(&mut loan);
        let actor = &self.tree[&caller];
        let mut context = Context {
            now: time(at),
            ids: &mut self.ids,
        };
        let result = service
            .control_remote_session(
                &self.first,
                &actor.id,
                &presented(&actor.secret),
                &address,
                action,
                &mut context,
            )
            .await
            .unwrap();
        let target = self.tree.get_mut(&Remote).unwrap();
        let allowed = target.creator == Some(caller);
        if allowed {
            target.state = match action {
                Action::Close => State::Closed,
                Action::Reopen => State::Active,
            };
            assert!(
                matches!(result, Control::Saved { session_id, enrollment_id, closed_at }
                if session_id == target.id && &enrollment_id == self.second.enrollment_id()
                    && closed_at.is_some() == (target.state == State::Closed))
            );
        } else {
            assert_eq!(result, Control::NotAuthorized);
        }
        let row = service
            .lookup_registered_session_by_id(&self.store.organization, &target.id)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            (row.state, target.state),
            (Standing::Closed { .. }, State::Closed) | (Standing::Active {}, State::Active)
        ));
        match (allowed, action) {
            (true, Action::Close) => "starter close",
            (true, Action::Reopen) => "starter reopen",
            (false, Action::Close) => "other close",
            (false, Action::Reopen) => "other reopen",
        }
    }

    async fn probe(&mut self, step: Step, at: i64) -> &'static str {
        let starter = &self.tree[&Starter];
        let proof = presented(&starter.secret);
        let outside = &self.tree[&Outside];
        assert_ne!(outside.workspace, starter.workspace);
        let foreign =
            super::super::session_requests::fixture_address(self.second.machine_id(), "foreign");
        let other = workspace(outside.workspace);
        let remote = self.address_for_remote();
        let mut loan = SqliteTransaction {
            connection: &mut self.db,
            organization: &self.store.organization,
            reads: self.store.reads.clone(),
        };
        let mut service = SessionService::in_transaction(&mut loan);
        let mut context = Context {
            now: time(at),
            ids: &mut self.ids,
        };
        match step {
            Step::ForbiddenStart(actor, kind) => {
                let level = depth(&self.tree, actor);
                let (from, to) = if actor == Helper {
                    (&self.second, &self.first)
                } else {
                    (&self.first, &self.second)
                };
                let caller = &self.tree[&actor];
                let result = service
                    .authorize_parent_remote_create(
                        from,
                        &caller.id,
                        &presented(&caller.secret),
                        to.machine_id(),
                        None,
                        kind,
                        &mut context,
                    )
                    .await
                    .unwrap();
                assert_eq!(result, Err(Refusal::CreatorNotAllowed));
                match (kind, level) {
                    (Kind::Delegate, 2) => "too deep",
                    (Kind::Ordinary, 1 | 2) => "helper ordinary",
                    _ => panic!("unexpected refusal for {actor:?} at depth {level}"),
                }
            }
            Step::CrossStart => {
                assert_eq!(
                    service
                        .authorize_parent_remote_create(
                            &self.first,
                            &starter.id,
                            &proof,
                            self.second.machine_id(),
                            Some(other),
                            Kind::Ordinary,
                            &mut context
                        )
                        .await
                        .unwrap(),
                    Err(Refusal::CrossWorkspaceDelegateDenied)
                );
                "cross start"
            }
            Step::CrossList => {
                assert_eq!(
                    service
                        .authorize_workspace_listing(
                            &self.first,
                            &starter.id,
                            &proof,
                            Some(&other),
                            &mut context
                        )
                        .await
                        .unwrap(),
                    Err(Denial::CrossWorkspaceDenied)
                );
                "cross list"
            }
            // Stage and prompt use the same target authority.
            Step::CrossStage | Step::CrossPrompt => {
                assert_eq!(
                    service
                        .authorize_prompt_target(
                            &self.first,
                            &starter.id,
                            &proof,
                            &foreign,
                            &mut context
                        )
                        .await
                        .unwrap(),
                    Err(Denial::CrossWorkspaceDenied)
                );
                if step == Step::CrossStage {
                    "cross stage"
                } else {
                    "cross prompt"
                }
            }
            Step::CrossReport => {
                assert_eq!(
                    service
                        .authorize_prompt_report(&self.second, &foreign, &starter.id)
                        .await
                        .unwrap(),
                    Err(Denial::CrossWorkspaceDenied)
                );
                "cross report"
            }
            Step::ForeignReport => {
                assert_eq!(
                    service
                        .authorize_prompt_report(&self.first, &foreign, &starter.id)
                        .await
                        .unwrap(),
                    Err(Denial::NotAuthorized)
                );
                "foreign report"
            }
            Step::CrossControl => {
                assert_eq!(
                    service
                        .control_remote_session(
                            &self.first,
                            &starter.id,
                            &proof,
                            &foreign,
                            Action::Close,
                            &mut context
                        )
                        .await
                        .unwrap(),
                    Control::CrossWorkspaceDenied
                );
                "cross control"
            }
            Step::ClosedReport => {
                assert_eq!(self.tree[&Remote].state, State::Closed);
                let dest = service
                    .authorize_prompt_report(&self.second, &remote, &starter.id)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(dest.session_id, starter.id);
                "closed report"
            }
            _ => panic!("not an authority probe: {step:?}"),
        }
    }

    fn address_for_remote(&self) -> SessionRef {
        super::super::session_requests::fixture_address(self.second.machine_id(), "ordinary remote")
    }

    async fn end_starter(&mut self, at: i64) -> &'static str {
        let starter = &self.tree[&Starter].id;
        self.store
            .apply_with_connection(
                Operation::End(EndFleetSession {
                    target: EndSessionTarget::CentralId {
                        session_id: starter.clone(),
                        attachment_generation: AttachmentGeneration::INITIAL,
                    },
                    cause: RouterEndCause::EndedForGood {},
                }),
                at,
                Some(&self.first),
            )
            .await
            .unwrap();
        let mut loan = SqliteTransaction {
            connection: &mut self.db,
            organization: &self.store.organization,
            reads: self.store.reads.clone(),
        };
        let mut service = SessionService::in_transaction(&mut loan);
        assert!(matches!(
            service.approval_chain_fact(starter).await.unwrap(),
            ApprovalChainSession::Ended { .. }
        ));
        for actor in [Local, Remote] {
            assert!(matches!(
                service
                    .approval_chain_fact(&self.tree[&actor].id)
                    .await
                    .unwrap(),
                ApprovalChainSession::Live { parent: None, .. }
            ));
        }
        self.tree.get_mut(&Starter).unwrap().state = State::Ended;
        "independent ordinary"
    }
}

impl Pending {
    fn request(&self, tree: &Tree, child: Actor, mismatch: bool) -> RegisterFleetSession {
        let actor = &tree[&self.creator];
        let kind = if (self.kind == Kind::Delegate) != mismatch {
            SessionKind::Delegate {
                parent: actor.id.clone(),
            }
        } else {
            SessionKind::Ordinary {}
        };
        let name = match child {
            Remote => "ordinary remote",
            Helper => "delegate",
            Grandchild => "grandchild",
            _ => panic!("not a grant target"),
        };
        grant_request(
            name,
            workspace(actor.workspace),
            HarnessKind::Claude,
            kind,
            self.grant.clone(),
            RegisterMode::Initial {},
        )
    }
}
