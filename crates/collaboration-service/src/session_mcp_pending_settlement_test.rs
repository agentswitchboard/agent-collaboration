use std::{future::Future, pin::Pin, sync::Arc};

use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator as _};
use collaboration_protocol::{
    EndpointId, EndpointRef, OperationId, SessionId, SessionRef, UuidIdentity,
};
use futures_util::FutureExt as _;
use hegel::generators as gs;

use crate::{PendingMcpTokenGuard, SessionMcpTokenRegistry};

fn test_endpoint() -> EndpointRef {
    EndpointRef {
        service_id: UuidIdentity::try_from("01960000-0000-7000-8000-000000000001".to_owned())
            .expect("valid uuid"),
        endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("valid endpoint"),
    }
}

fn test_session(id: &str) -> SessionRef {
    SessionRef {
        endpoint: test_endpoint(),
        session_id: SessionId::try_from(id.to_owned()).expect("valid session id"),
    }
}

type SettlingWait = Pin<Box<dyn Future<Output = McpTokenAuthOutcome> + Send>>;

/// Authenticates `token`, which must still be pending, and answers its unsettled wait.
fn awaiting_bind(registry: &SessionMcpTokenRegistry, token: &str) -> SettlingWait {
    match registry.authenticate(token) {
        McpTokenAuthOutcome::AwaitingBind(wait) => Box::pin(wait.settle()),
        other => panic!("a pending token must await its bind, got {other:?}"),
    }
}

#[test]
fn a_pending_token_s_wait_settles_as_the_session_its_creation_binds() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    assert!(
        (&mut wait).now_or_never().is_none(),
        "the wait must not settle before the bind"
    );
    let session = test_session("bound-after-wait");

    // Act
    assert!(registry.bind_pending(&pending.handle(), session.clone()));

    // Assert
    assert_eq!(
        wait.now_or_never(),
        Some(McpTokenAuthOutcome::Authenticated(session))
    );
    assert_eq!(registry.pending_bind_waiters(&pending.handle()), 0);
}

#[test]
fn a_pending_token_s_wait_is_refused_when_its_creation_revokes_it() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    assert!((&mut wait).now_or_never().is_none());

    // Act
    registry.revoke_pending(&pending.handle());

    // Assert
    assert_eq!(wait.now_or_never(), Some(McpTokenAuthOutcome::Rejected));
}

#[test]
fn a_pending_token_s_wait_is_refused_when_the_registry_revokes_everything() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    assert!((&mut wait).now_or_never().is_none());

    // Act
    registry.revoke_all();

    // Assert
    assert_eq!(wait.now_or_never(), Some(McpTokenAuthOutcome::Rejected));
}

#[test]
fn a_creation_that_ends_without_binding_refuses_the_waiting_request() {
    // Arrange: the custody guard every creation holds, dropped without a bind.
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let guard = PendingMcpTokenGuard::new(Arc::clone(&registry), pending.handle());
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    assert_eq!(registry.pending_bind_waiters(&pending.handle()), 1);
    assert!((&mut wait).now_or_never().is_none());

    // Act
    drop(guard);

    // Assert
    assert_eq!(wait.now_or_never(), Some(McpTokenAuthOutcome::Rejected));
}

/// One step of a pending token's life, as requests and its creation interleave.
#[derive(Debug)]
enum Step {
    Authenticate,
    Poll(usize),
    Bind(usize),
    RevokePending,
    RevokeAll,
}

fn draw_step(case: &hegel::TestCase) -> Step {
    match case.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
        0 => Step::Authenticate,
        1 => Step::Poll(case.draw(gs::integers::<usize>().min_value(0).max_value(15))),
        2 => Step::Bind(case.draw(gs::integers::<usize>().min_value(0).max_value(1))),
        3 => Step::RevokePending,
        _ => Step::RevokeAll,
    }
}

/// What the registry should hold for the token.
#[derive(Clone, Debug)]
enum TokenModel {
    Pending,
    Bound(SessionRef),
    Gone,
}

/// A request's wait, with the outcome its creation's first settlement after the request
/// arrived must give it (`None` while that creation has not settled).
struct ModelWait {
    wait: Option<SettlingWait>,
    settles_as: Option<McpTokenAuthOutcome>,
}

#[hegel::test(test_cases = 200)]
fn every_wait_settles_as_the_first_bind_or_revoke_after_it_and_never_before(case: hegel::TestCase) {
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let token = pending.bearer_token().to_owned();
    let sessions = [test_session("interleaved-a"), test_session("interleaved-b")];
    let mut model = TokenModel::Pending;
    let mut waits: Vec<ModelWait> = Vec::new();
    // `Some(session)` when the creation binds, `None` when it revokes.
    let settle_unsettled = |waits: &mut Vec<ModelWait>, bound: Option<&SessionRef>| {
        for wait in waits.iter_mut().filter(|wait| wait.settles_as.is_none()) {
            wait.settles_as = Some(bound.map_or(McpTokenAuthOutcome::Rejected, |session| {
                McpTokenAuthOutcome::Authenticated(session.clone())
            }));
        }
    };

    let steps = case.draw(gs::integers::<usize>().min_value(1).max_value(16));
    for _ in 0..steps {
        let step = draw_step(&case);
        match (&step, model.clone()) {
            (Step::Authenticate, TokenModel::Pending) => waits.push(ModelWait {
                wait: Some(awaiting_bind(&registry, &token)),
                settles_as: None,
            }),
            (Step::Authenticate, TokenModel::Bound(session)) => assert_eq!(
                registry.authenticate(&token),
                McpTokenAuthOutcome::Authenticated(session)
            ),
            (Step::Authenticate, TokenModel::Gone) => {
                assert_eq!(registry.authenticate(&token), McpTokenAuthOutcome::Rejected);
            }
            (Step::Poll(index), _) => {
                let polled = index % waits.len().max(1);
                if let Some(entry) = waits.get_mut(polled)
                    && let Some(mut wait) = entry.wait.take()
                {
                    match (wait.as_mut().now_or_never(), &entry.settles_as) {
                        (None, None) => entry.wait = Some(wait),
                        (Some(outcome), Some(expected)) => assert_eq!(&outcome, expected),
                        (polled, expected) => {
                            panic!("{step:?}: polled {polled:?}, model expected {expected:?}")
                        }
                    }
                }
            }
            (Step::Bind(index), current) => {
                let session = sessions[*index].clone();
                let bound = registry.bind_pending(&pending.handle(), session.clone());
                assert_eq!(bound, matches!(current, TokenModel::Pending));
                if bound {
                    settle_unsettled(&mut waits, Some(&session));
                    model = TokenModel::Bound(session);
                }
            }
            (Step::RevokePending, current) => {
                registry.revoke_pending(&pending.handle());
                if matches!(current, TokenModel::Pending) {
                    settle_unsettled(&mut waits, None);
                    model = TokenModel::Gone;
                }
            }
            (Step::RevokeAll, _) => {
                registry.revoke_all();
                settle_unsettled(&mut waits, None);
                model = TokenModel::Gone;
            }
        }
        let live_unsettled = waits.iter().filter(|wait| wait.wait.is_some()).count();
        let expected_waiters = match model {
            TokenModel::Pending => live_unsettled,
            TokenModel::Bound(_) | TokenModel::Gone => 0,
        };
        assert_eq!(
            registry.pending_bind_waiters(&pending.handle()),
            expected_waiters,
            "after {step:?}"
        );
    }

    // Every wait still open settles exactly as the model says; one whose creation never
    // settled is still waiting, and then is refused when that creation revokes its token.
    if matches!(model, TokenModel::Pending) {
        for entry in &mut waits {
            if let Some(wait) = entry.wait.as_mut() {
                assert!(
                    wait.as_mut().now_or_never().is_none(),
                    "settled before bind"
                );
            }
        }
        registry.revoke_pending(&pending.handle());
        settle_unsettled(&mut waits, None);
    }
    for entry in waits {
        if let Some(wait) = entry.wait {
            assert_eq!(wait.now_or_never(), entry.settles_as);
        }
    }
}
