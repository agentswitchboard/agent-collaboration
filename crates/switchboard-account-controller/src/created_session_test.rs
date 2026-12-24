//! A selection made before the harness names its session: it settles once, through
//! the controller, pool and person that made it, only onto the profile it chose,
//! and its load lasts exactly as long as the returned guard.
use super::*;

struct Setup {
    ports: Ports,
    ctrl: AccountController<Ports, Ports, Ports, SixthHarness>,
    person: PersonId,
    scope: ExhaustionScope,
}
async fn setup(profiles: &[u8]) -> (Setup, Vec<Id>) {
    let ports = Ports::default();
    let (person, codex) = scope(1);
    let scope = ExhaustionScope {
        harness: Harness::Claude,
        ..codex
    };
    let mut ids = Vec::new();
    for key in profiles {
        ids.push(add(&ports, &scope, *key).await);
    }
    let ctrl = controller(&ports, 1);
    (
        Setup {
            ports,
            ctrl,
            person,
            scope,
        },
        ids,
    )
}
impl Setup {
    fn request(&self) -> PoolRequest<'_> {
        personal_pool(&self.person, &self.scope)
    }
    fn claude_session(&self, name: &str) -> SessionRef {
        let session = session(&self.scope, name);
        self.ports
            .0
            .session_harnesses
            .lock()
            .unwrap()
            .insert(session.clone(), Harness::Claude);
        session
    }
    fn load(&self, id: Id) -> (u32, u32) {
        let load = self.ctrl.load_snapshot_for(id).unwrap();
        (load.active_sessions, load.in_flight_reservations)
    }
    async fn pin(&self, session: &SessionRef) -> Option<Id> {
        self.ports.pinned_profile(session).await.unwrap()
    }
}

#[tokio::test]
async fn a_settled_selection_pins_its_own_profile_and_loads_it_until_the_guard_drops() {
    let (s, ids) = setup(&[4, 5]).await;
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let id = pending.profile_id();
    assert!(ids.contains(&id));
    assert_eq!(s.load(id), (0, 1));
    let created = s.claude_session("created");
    let guard = s
        .ctrl
        .pin_created_session(&s.request(), &created, pending)
        .await
        .unwrap();
    assert_eq!(s.pin(&created).await, Some(id));
    assert_eq!(s.load(id), (1, 0));
    drop(guard);
    assert_eq!(s.load(id), (0, 0));
    // Dropped unsettled, a selection releases its reservation too.
    let unused = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let reserved = unused.profile_id();
    drop(unused);
    assert_eq!(s.load(reserved), (0, 0));
}

/// Every settlement outside the selection's own controller, pool or harness is
/// refused before a pin is written, and its reservation is released.
#[tokio::test]
async fn a_selection_settles_only_where_it_was_made() {
    let (s, _) = setup(&[4]).await;
    let refused = async |request: &PoolRequest<'_>, session: &SessionRef, pending| {
        s.ctrl
            .pin_created_session(request, session, pending)
            .await
            .is_err()
    };
    // Another controller over the same stores and profiles.
    let other = controller(&s.ports, 1);
    let foreign = other.select_for_new_session(&s.request()).await.unwrap();
    let session_one = s.claude_session("foreign-controller");
    assert!(refused(&s.request(), &session_one, foreign).await);
    assert_eq!(s.pin(&session_one).await, None);

    // Another person's pool of the same harness, on this controller.
    let (stranger, strangers) = scope(2);
    let strangers = ExhaustionScope {
        harness: Harness::Claude,
        ..strangers
    };
    add(&s.ports, &strangers, 6).await;
    let theirs = || personal_pool(&stranger, &strangers);
    for (selected_for, settled_for) in [(s.request(), theirs()), (theirs(), s.request())] {
        let pending = s.ctrl.select_for_new_session(&selected_for).await.unwrap();
        let id = pending.profile_id();
        let session_two = s.claude_session("foreign-pool");
        assert!(refused(&settled_for, &session_two, pending).await);
        assert_eq!(s.pin(&session_two).await, None);
        assert_eq!(s.load(id), (0, 0));
    }

    // The profile left the pool between selection and settlement.
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let id = pending.profile_id();
    let mut moved = s.ports.load_profile(id).await.unwrap().unwrap();
    let original = moved.clone();
    moved.credential = strangers.eligibility.clone();
    s.ports.save_profile(&moved).await.unwrap();
    let session_three = s.claude_session("left-the-pool");
    assert!(refused(&s.request(), &session_three, pending).await);
    assert_eq!(s.pin(&session_three).await, None);
    s.ports.save_profile(&original).await.unwrap();
    // Nor may the pool it moved into settle a selection that pool never made.
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    s.ports.save_profile(&moved).await.unwrap();
    assert!(refused(&theirs(), &session_three, pending).await);
    assert_eq!(s.pin(&session_three).await, None);
    s.ports.save_profile(&original).await.unwrap();

    // A session of another harness.
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let codex = session(&s.scope, "codex");
    assert!(refused(&s.request(), &codex, pending).await);
    assert_eq!(s.pin(&codex).await, None);
    assert_eq!(s.load(id), (0, 0));
}

#[tokio::test]
async fn a_session_another_profile_already_holds_keeps_its_winner() {
    let (s, ids) = setup(&[4, 5]).await;
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let id = pending.profile_id();
    let rival = ids.into_iter().find(|other| *other != id).unwrap();
    let created = s.claude_session("contended");
    s.ports.pin_if_absent(&created, rival).await.unwrap();
    assert!(matches!(
        s.ctrl
            .pin_created_session(&s.request(), &created, pending)
            .await,
        Err(ControllerError::Port(Error::NotSupported))
    ));
    assert_eq!(s.pin(&created).await, Some(rival));
    assert_eq!(s.load(id), (0, 0));
}

/// Moving off a profile that ran out is one failover; staying on its successor is
/// not another.
#[tokio::test]
async fn selecting_past_an_exhausted_profile_reports_one_failover() {
    let (s, ids) = setup(&[4, 5]).await;
    let first = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let from = first.profile_id();
    let to = ids.into_iter().find(|other| *other != from).unwrap();
    let mut spent = quota(100);
    spent.ordinary_usage_allowed = Some(false);
    s.ctrl
        .observe_quota(&s.request(), from, spent, Kind::SparseIncremental, true)
        .await
        .unwrap();
    for _ in 0..2 {
        let next = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
        assert_eq!(next.profile_id(), to);
    }
    let moves: Vec<_> = s
        .ports
        .0
        .events
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| {
            if let Event::AccountFailoverTriggered {
                from_profile_id,
                to_profile_id,
                ..
            } = event
            {
                Some((*from_profile_id, *to_profile_id))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(moves, [(from, to)]);
}

/// A commercial pool serves many people, but a selection belongs to one of them.
#[tokio::test]
async fn a_commercial_selection_settles_only_for_the_person_it_was_made_for() {
    let (mut s, _) = setup(&[]).await;
    s.scope.eligibility = CredentialClass::OrgCommercial {
        organization_id: "fixture-org".into(),
        workspace_id: String::from(Id::new_v7(3, [3; 10])).parse().unwrap(),
    };
    let id = add(&s.ports, &s.scope, 7).await;
    let (colleague, _) = scope(2);
    let created = s.claude_session("commercial");
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    assert!(matches!(
        s.ctrl
            .pin_created_session(&personal_pool(&colleague, &s.scope), &created, pending)
            .await,
        Err(ControllerError::OutsideScope)
    ));
    assert_eq!(s.pin(&created).await, None);
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let request = s.request();
    let settled = s.ctrl.pin_created_session(&request, &created, pending);
    let _load = settled.await.unwrap();
    assert_eq!(s.pin(&created).await, Some(id));
}

/// One person's own pool and the commercial pool they also use stay apart, even for
/// a profile that moved from the first into the second.
#[tokio::test]
async fn a_selection_never_settles_in_another_pool_of_the_same_person() {
    let (s, ids) = setup(&[4]).await;
    let commercial = ExhaustionScope {
        eligibility: CredentialClass::OrgCommercial {
            organization_id: "fixture-org".into(),
            workspace_id: String::from(Id::new_v7(3, [3; 10])).parse().unwrap(),
        },
        ..s.scope.clone()
    };
    let pending = s.ctrl.select_for_new_session(&s.request()).await.unwrap();
    let mut moved = s.ports.load_profile(ids[0]).await.unwrap().unwrap();
    moved.credential = commercial.eligibility.clone();
    s.ports.save_profile(&moved).await.unwrap();
    let created = s.claude_session("other-pool");
    assert!(matches!(
        s.ctrl
            .pin_created_session(&personal_pool(&s.person, &commercial), &created, pending)
            .await,
        Err(ControllerError::OutsideScope)
    ));
    assert_eq!(s.pin(&created).await, None);
}
