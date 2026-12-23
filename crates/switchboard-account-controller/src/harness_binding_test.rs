//! A session takes profiles only from its own endpoint's harness: on create,
//! restore, warm turns and exhaustion notices, and whoever wrote the pin.
use super::*;

fn refused_as_wrong_harness<T>(result: Result<T, ControllerError>) -> bool {
    matches!(result, Err(ControllerError::Port(Error::NotSupported)))
}

fn claude_session(ports: &Ports, scope: &ExhaustionScope, name: &str) -> SessionRef {
    let session = session(scope, name);
    ports
        .0
        .session_harnesses
        .lock()
        .unwrap()
        .insert(session.clone(), Harness::Claude);
    session
}

#[tokio::test]
async fn a_codex_request_never_pins_onto_a_claude_session() {
    let ports = Ports::default();
    let ctrl = controller(&ports, 1);
    let (person, codex) = scope(1);
    add(&ports, &codex, 3).await;
    let claude = claude_session(&ports, &codex, "claude-one");
    let request = personal_pool(&person, &codex);
    assert!(refused_as_wrong_harness(
        ctrl.select_and_pin_new_session(&request, &claude, None, true)
            .await
    ));
    assert!(refused_as_wrong_harness(
        ctrl.acquire_pinned_session(&request, &claude, true).await
    ));
    assert!(refused_as_wrong_harness(
        ctrl.acquire_cache_warm_pin(&request, &claude).await
    ));
    assert_eq!(ports.pinned_profile(&claude).await.unwrap(), None);
    let own = session(&codex, "codex-one");
    assert!(
        ctrl.select_and_pin_new_session(&request, &own, None, true)
            .await
            .is_ok()
    );
}

/// A Codex profile written onto a Claude session by any other path is refused on
/// every read, and a Claude request still cannot use the session through it.
#[tokio::test]
async fn a_stray_cross_harness_pin_is_never_honoured() {
    let ports = Ports::default();
    let ctrl = controller(&ports, 1);
    let (person, codex) = scope(1);
    let codex_profile = add(&ports, &codex, 3).await;
    let claude_scope = ExhaustionScope {
        harness: Harness::Claude,
        ..codex.clone()
    };
    add(&ports, &claude_scope, 4).await;
    let claude = claude_session(&ports, &codex, "claude-one");
    ports.pin_if_absent(&claude, codex_profile).await.unwrap();
    let request = personal_pool(&person, &claude_scope);
    assert!(refused_as_wrong_harness(
        ctrl.select_and_pin_new_session(&request, &claude, None, true)
            .await
    ));
    assert!(refused_as_wrong_harness(
        ctrl.acquire_pinned_session(&request, &claude, true).await
    ));
    assert!(refused_as_wrong_harness(
        ctrl.acquire_cache_warm_pin(&request, &claude).await
    ));
    assert!(refused_as_wrong_harness(
        ctrl.acquire_cache_warm_pin_for_pinned(&claude_scope.machine_id, &claude)
            .await
    ));
}

/// A contended create whose durable winner names another harness's profile is
/// refused rather than adopted.
#[tokio::test]
async fn a_competing_winner_from_another_harness_is_refused() {
    let ports = Ports::default();
    let ctrl = controller(&ports, 1);
    let (person, codex) = scope(1);
    let codex_profile = add(&ports, &codex, 3).await;
    let claude_scope = ExhaustionScope {
        harness: Harness::Claude,
        ..codex.clone()
    };
    add(&ports, &claude_scope, 4).await;
    let claude = claude_session(&ports, &codex, "claude-one");
    let request = personal_pool(&person, &claude_scope);
    let create = ctrl.select_and_pin_new_session(&request, &claude, None, true);
    tokio::pin!(create);
    // The pin port yields once after selection and before the conditional write;
    // the stray winner lands in that gap.
    std::future::poll_fn(|cx| {
        assert!(create.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    ports
        .0
        .pins
        .lock()
        .unwrap()
        .insert(claude.clone(), codex_profile);
    assert!(
        refused_as_wrong_harness(create.await),
        "a stray winner was adopted"
    );
}

/// Exhaustion notices name only sessions pinned to this harness's pool.
#[tokio::test]
async fn exhaustion_notices_skip_a_session_with_a_stray_pin() {
    let ports = Ports::default();
    let ctrl = controller(&ports, 100);
    let (person, codex) = scope(1);
    let profile = add(&ports, &codex, 3).await;
    let own = session(&codex, "codex-one");
    ports.pin_if_absent(&own, profile).await.unwrap();
    let stray = claude_session(&ports, &codex, "claude-one");
    ports.pin_if_absent(&stray, profile).await.unwrap();
    let fresh = session(&codex, "codex-two");
    let active = [own.clone(), stray, fresh.clone()];
    let request = PoolRequest {
        active_sessions: &active,
        ..personal_pool(&person, &codex)
    };
    assert!(
        ctrl.select_and_pin_new_session(&request, &fresh, None, true)
            .await
            .is_err()
    );
    let events = ports.0.events.lock().unwrap().clone();
    let affected = events
        .iter()
        .find_map(|event| {
            if let Event::AllAccountsExhausted {
                affected_sessions, ..
            } = event
            {
                Some(affected_sessions.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(affected, vec![own]);
}

/// A session the harness names only after it was created is pinned to the profile
/// chosen before the create, only on its own harness's endpoint, and never over a
/// pin another profile already holds.
#[tokio::test]
async fn a_created_session_is_pinned_to_its_selected_profile_and_never_moved() {
    let ports = Ports::default();
    let ctrl = controller(&ports, 1);
    let (person, codex) = scope(1);
    let claude_scope = ExhaustionScope {
        harness: Harness::Claude,
        ..codex.clone()
    };
    let selected = add(&ports, &claude_scope, 4).await;
    let other = add(&ports, &claude_scope, 5).await;
    let request = personal_pool(&person, &claude_scope);
    let (id, guard) = ctrl.select_for_new_session(&request).await.unwrap();
    assert!(id == selected || id == other);
    let codex_session = session(&codex, "codex-one");
    assert!(refused_as_wrong_harness(
        ctrl.pin_created_session(&request, &codex_session, id, &guard)
            .await
    ));
    assert_eq!(ports.pinned_profile(&codex_session).await.unwrap(), None);
    let created = claude_session(&ports, &codex, "claude-created");
    ctrl.pin_created_session(&request, &created, id, &guard)
        .await
        .unwrap();
    assert_eq!(ports.pinned_profile(&created).await.unwrap(), Some(id));
    let elsewhere = if id == selected { other } else { selected };
    assert!(refused_as_wrong_harness(
        ctrl.pin_created_session(&request, &created, elsewhere, &guard)
            .await
    ));
    assert_eq!(ports.pinned_profile(&created).await.unwrap(), Some(id));
}
