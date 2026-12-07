use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use collaboration_contracts::{McpTokenAuthOutcome, SessionMcpTokenAuthenticator as _};
use collaboration_protocol::{
    EndpointId, EndpointRef, OperationId, SessionId, SessionRef, UuidIdentity,
};
use futures_util::FutureExt as _;
use hegel::generators as gs;
use tokio::{
    sync::{Barrier, watch},
    task::JoinHandle,
};

use super::{PendingSettlement, bind_wait};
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

/// Counts the wake-ups a parked request receives.
#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Polls `wait` once with a counting waker, as the middleware parks a request.
fn park(wait: &mut SettlingWait) -> Arc<WakeCount> {
    let wakes = Arc::new(WakeCount::default());
    let waker = Waker::from(Arc::clone(&wakes));
    assert!(
        wait.as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending(),
        "the wait must not settle before its creation does"
    );
    wakes
}

/// Polls a parked `wait` again, after asserting its settlement woke it.
fn poll_after_wake(wait: &mut SettlingWait, wakes: &Arc<WakeCount>) -> Poll<McpTokenAuthOutcome> {
    assert!(
        wakes.0.load(Ordering::SeqCst) > 0,
        "the parked request was never woken"
    );
    let waker = Waker::from(Arc::clone(wakes));
    wait.as_mut().poll(&mut Context::from_waker(&waker))
}

#[test]
fn a_pending_token_s_wait_settles_as_the_session_its_creation_binds() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    let wakes = park(&mut wait);
    let session = test_session("bound-after-wait");

    // Act
    assert!(registry.bind_pending(&pending.handle(), session.clone()));

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Authenticated(session))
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
    let wakes = park(&mut wait);

    // Act
    registry.revoke_pending(&pending.handle());

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Rejected)
    );
}

#[test]
fn a_pending_token_s_wait_is_refused_when_the_registry_revokes_everything() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    let wakes = park(&mut wait);

    // Act
    registry.revoke_all();

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Rejected)
    );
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
    let wakes = park(&mut wait);

    // Act
    drop(guard);

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Rejected)
    );
}

#[test]
fn dropping_the_registry_wakes_a_parked_request_and_refuses_it() {
    // Arrange
    let registry = SessionMcpTokenRegistry::new();
    let pending = registry
        .mint_pending(test_endpoint(), OperationId::generate(), None)
        .expect("mint pending");
    let mut wait = awaiting_bind(&registry, pending.bearer_token());
    let wakes = park(&mut wait);

    // Act
    drop(registry);

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Rejected)
    );
}

#[test]
fn a_settlement_dropped_without_a_value_wakes_its_waiter_and_reads_as_revoked() {
    // Arrange: no `Revoked` is ever sent; only the sending half goes away.
    let (settlement, receiver) = watch::channel(PendingSettlement::Waiting);
    let mut wait: SettlingWait = Box::pin(bind_wait(receiver).settle());
    let wakes = park(&mut wait);

    // Act
    drop(settlement);

    // Assert
    assert_eq!(
        poll_after_wake(&mut wait, &wakes),
        Poll::Ready(McpTokenAuthOutcome::Rejected)
    );
}

const RACE_ROUNDS: usize = 64;
const EARLY_REQUESTS: usize = 2;
const RACING_REQUESTS: usize = 8;

/// How every request of a round must end: as the bound session, or refused.
fn settled_as(binds: bool, session: &SessionRef) -> McpTokenAuthOutcome {
    if binds {
        McpTokenAuthOutcome::Authenticated(session.clone())
    } else {
        McpTokenAuthOutcome::Rejected
    }
}

/// Authenticates `token` and, when it is pending, waits for its creation to settle.
async fn authenticate_and_settle(
    registry: &SessionMcpTokenRegistry,
    token: &str,
) -> McpTokenAuthOutcome {
    match registry.authenticate(token) {
        McpTokenAuthOutcome::AwaitingBind(wait) => wait.settle().await,
        settled => settled,
    }
}

/// A lost wake-up would leave a request parked forever: a yield budget, not a clock, bounds
/// how long the round waits for every request to finish.
async fn until_finished(requests: &[JoinHandle<McpTokenAuthOutcome>], round: usize) {
    for _ in 0..1_000_000 {
        if requests.iter().all(JoinHandle::is_finished) {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("round {round}: a request was never woken by its token's settlement");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_racing_a_bind_or_revoke_across_tasks_all_settle_as_it() {
    for round in 0..RACE_ROUNDS {
        // Arrange: requests already waiting, and requests released together with the
        // creation's bind (even rounds) or revoke (odd rounds).
        let registry = Arc::new(SessionMcpTokenRegistry::new());
        let pending = registry
            .mint_pending(test_endpoint(), OperationId::generate(), None)
            .expect("mint pending");
        let token: Arc<str> = Arc::from(pending.bearer_token());
        let handle = pending.handle();
        let session = test_session("raced-session");
        let binds = round % 2 == 0;
        let mut requests: Vec<JoinHandle<McpTokenAuthOutcome>> = (0..EARLY_REQUESTS)
            .map(|_| tokio::spawn(awaiting_bind(&registry, &token)))
            .collect();
        let start = Arc::new(Barrier::new(RACING_REQUESTS + 1));
        requests.extend((0..RACING_REQUESTS).map(|_| {
            let (registry, token, start) = (
                Arc::clone(&registry),
                Arc::clone(&token),
                Arc::clone(&start),
            );
            tokio::spawn(async move {
                start.wait().await;
                authenticate_and_settle(&registry, &token).await
            })
        }));
        let settler = {
            let (registry, start, session) =
                (Arc::clone(&registry), Arc::clone(&start), session.clone());
            tokio::spawn(async move {
                start.wait().await;
                if binds {
                    assert!(registry.bind_pending(&handle, session));
                } else {
                    registry.revoke_pending(&handle);
                }
            })
        };

        // Act
        settler.await.expect("settler");

        // Assert
        until_finished(&requests, round).await;
        for request in requests {
            assert_eq!(
                request.await.expect("request"),
                settled_as(binds, &session),
                "round {round}"
            );
        }
        assert_eq!(
            registry.authenticate(&token),
            settled_as(binds, &session),
            "round {round}: a request after the settlement is answered at once"
        );
    }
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

/// Which interleavings the campaign actually exercised.
#[derive(Default)]
struct InterleavingReachability {
    authenticated_while_pending: AtomicUsize,
    authenticated_after_bind: AtomicUsize,
    authenticated_after_revoke: AtomicUsize,
    bound_with_waiters: AtomicUsize,
    revoked_pending_with_waiters: AtomicUsize,
    revoked_all_with_waiters: AtomicUsize,
    polled_still_waiting: AtomicUsize,
    polled_settled: AtomicUsize,
}

impl InterleavingReachability {
    fn hit(counter: &AtomicUsize) {
        counter.fetch_add(1, Ordering::SeqCst);
    }

    fn assert_all_reached(&self) {
        for (path, counter) in [
            (
                "authenticate while pending",
                &self.authenticated_while_pending,
            ),
            ("authenticate after bind", &self.authenticated_after_bind),
            (
                "authenticate after revoke",
                &self.authenticated_after_revoke,
            ),
            ("bind with waiters", &self.bound_with_waiters),
            (
                "revoke_pending with waiters",
                &self.revoked_pending_with_waiters,
            ),
            ("revoke_all with waiters", &self.revoked_all_with_waiters),
            ("poll still waiting", &self.polled_still_waiting),
            ("poll settled", &self.polled_settled),
        ] {
            assert!(
                counter.load(Ordering::SeqCst) > 0,
                "the campaign never reached: {path}"
            );
        }
    }
}

#[test]
fn every_wait_settles_as_the_first_bind_or_revoke_after_it_and_never_before() {
    let reach = InterleavingReachability::default();
    hegel::Hegel::new(|case| run_interleaving(&case, &reach))
        .settings(hegel::Settings::new().test_cases(200))
        .run();
    reach.assert_all_reached();
}

fn run_interleaving(case: &hegel::TestCase, reach: &InterleavingReachability) {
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
        let step = draw_step(case);
        let waiting = waits.iter().any(|wait| wait.settles_as.is_none());
        match (&step, model.clone()) {
            (Step::Authenticate, TokenModel::Pending) => {
                InterleavingReachability::hit(&reach.authenticated_while_pending);
                waits.push(ModelWait {
                    wait: Some(awaiting_bind(&registry, &token)),
                    settles_as: None,
                });
            }
            (Step::Authenticate, TokenModel::Bound(session)) => {
                InterleavingReachability::hit(&reach.authenticated_after_bind);
                assert_eq!(
                    registry.authenticate(&token),
                    McpTokenAuthOutcome::Authenticated(session)
                );
            }
            (Step::Authenticate, TokenModel::Gone) => {
                InterleavingReachability::hit(&reach.authenticated_after_revoke);
                assert_eq!(registry.authenticate(&token), McpTokenAuthOutcome::Rejected);
            }
            (Step::Poll(index), _) => {
                let polled = index % waits.len().max(1);
                if let Some(entry) = waits.get_mut(polled)
                    && let Some(mut wait) = entry.wait.take()
                {
                    match (wait.as_mut().now_or_never(), &entry.settles_as) {
                        (None, None) => {
                            InterleavingReachability::hit(&reach.polled_still_waiting);
                            entry.wait = Some(wait);
                        }
                        (Some(outcome), Some(expected)) => {
                            InterleavingReachability::hit(&reach.polled_settled);
                            assert_eq!(&outcome, expected);
                        }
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
                    if waiting {
                        InterleavingReachability::hit(&reach.bound_with_waiters);
                    }
                    settle_unsettled(&mut waits, Some(&session));
                    model = TokenModel::Bound(session);
                }
            }
            (Step::RevokePending, current) => {
                registry.revoke_pending(&pending.handle());
                if matches!(current, TokenModel::Pending) {
                    if waiting {
                        InterleavingReachability::hit(&reach.revoked_pending_with_waiters);
                    }
                    settle_unsettled(&mut waits, None);
                    model = TokenModel::Gone;
                }
            }
            (Step::RevokeAll, _) => {
                if waiting {
                    InterleavingReachability::hit(&reach.revoked_all_with_waiters);
                }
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
