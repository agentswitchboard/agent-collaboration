#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use codex_router_host::MessageUnitExhaustionDelivery;
use collaboration_service::collaboration_application::message_operations::MessageCallerAdmission;
use std::sync::Mutex;
use switchboard_coordination_ports::message_tools::*;

#[derive(Default)]
pub(super) struct Observations {
    pub(super) events: Mutex<Vec<AccountRouterHookEvent>>,
    pub(super) local: Mutex<Vec<(SessionRef, String)>>,
    writes: Mutex<Vec<DirectMessageWrite>>,
    human: Mutex<Vec<String>>,
}
impl MessageCallerAdmission for Observations {
    fn admit(&self, id: Option<SessionId>) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        Box::pin(async move {
            Ok(AdmittedLocalSession::admitted_by_local_session_directory(
                SessionRef {
                    machine_id: String::from(key(1)).parse().unwrap(),
                    session_id: id.unwrap(),
                },
            ))
        })
    }
}
impl MessageUnitPort for Observations {
    fn submit<'a>(
        &'a self,
        caller: &'a AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'a, MessageSendOutcome> {
        self.submit_silent(caller.address(), write)
    }
    fn submit_silent<'a>(
        &'a self,
        sender: &'a SessionRef,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'a, MessageSendOutcome> {
        assert_ne!(&write.to, sender);
        let outcome = MessageSendOutcome::Answered {
            request_id: write.request_id.clone(),
            message_id: String::from(key(7)).parse().unwrap(),
        };
        self.writes.lock().unwrap().push(write);
        Box::pin(std::future::ready(Ok(outcome)))
    }
    fn read_inbox<'a>(
        &'a self,
        _: &'a AdmittedLocalSession,
        _: MessageInboxRead,
    ) -> MessageOperationFuture<'a, MessageInboxPage> {
        Box::pin(std::future::ready(Err(
            MessageToolRefusal::InboxUnavailable,
        )))
    }
    fn request_status<'a>(
        &'a self,
        _: &'a AdmittedLocalSession,
        _: RequestId,
    ) -> MessageOperationFuture<'a, MessageWriteStatus> {
        Box::pin(std::future::ready(Ok(
            MessageWriteStatus::StatusUnavailable,
        )))
    }
}

pub(super) struct Routes {
    pub(super) pins: ProviderSessionAccountPinStore,
    pub(super) observed: Arc<Observations>,
    pub(super) remote: MessageUnitExhaustionDelivery,
}
impl ExhaustionRoutes for Routes {
    async fn parent_of(&self, delegate: &SessionRef) -> Result<DelegateParent, AdapterPortError> {
        self.pins
            .delegate_parent(delegate, |central| async move {
                assert_eq!(central.as_str(), String::from(key(9)));
                Ok(SessionRef {
                    machine_id: String::from(key(8)).parse().unwrap(),
                    session_id: "remote".parse().unwrap(),
                })
            })
            .await
    }
    async fn local(&self, parent: &SessionRef, notice: &RenderedExhaustionNotice) -> LocalDelivery {
        if parent.session_id.as_str() == "offline" {
            return LocalDelivery::NotHere;
        }
        self.observed
            .local
            .lock()
            .unwrap()
            .push((parent.clone(), notice.summary_text.clone()));
        LocalDelivery::Delivered
    }
    async fn remote(
        &self,
        sender: &SessionRef,
        parent: &SessionRef,
        notice: &RenderedExhaustionNotice,
    ) -> Result<(), AdapterPortError> {
        self.remote.deliver(sender, parent, notice).await
    }
    fn human(&self, _: &SessionRef, notice: &RenderedExhaustionNotice) {
        self.observed
            .human
            .lock()
            .unwrap()
            .push(notice.summary_text.clone());
    }
    fn observe(&self, event: &AccountRouterHookEvent) {
        self.observed.events.lock().unwrap().push(event.clone());
    }
}

#[tokio::test]
async fn scoped_exhaustion_notifies_each_parent_once_and_rearms_on_restart_and_recovery() {
    use AccountRouterHookEvent as Event;
    let f = Fixture::new().await;
    let observed = Arc::new(Observations::default());
    let dispatch = || {
        ExhaustionDispatch::new(
            f.scope.machine_id.clone(),
            Routes {
                pins: f.pins.clone(),
                observed: observed.clone(),
                remote: MessageUnitExhaustionDelivery::new(observed.clone(), observed.clone()),
            },
        )
    };
    let remote = f.record("remote-child", None).await;
    {
        let mut store = f.store.lock().await;
        let target = store
            .session_target(&remote.session_id)
            .await
            .unwrap()
            .unwrap();
        store
            .set_parent_central_session_id(&target, &String::from(key(9)).parse().unwrap())
            .await
            .unwrap();
    }
    let sessions = [
        f.record("first", Some("parent")).await,
        f.record("second", Some("parent")).await,
        f.record("offline-child", Some("offline")).await,
        remote,
        f.record("human", None).await,
    ];
    let req = f.request(&sessions);
    let pending = f.record("pending", None).await;
    let a = key(3);
    let b = key(4);
    let runtime = f.runtime(dispatch()).await;
    let ctrl = runtime.controller();
    for id in [3, 4] {
        let mut profile = f.profile(id);
        if id == 4 {
            profile.auth_method = HarnessAuthMethod::ApiKey;
        }
        ctrl.store().save_profile(&profile).await.unwrap();
    }
    let mut other = f.profile(5);
    other.owner_person_id = String::from(key(6)).parse().unwrap();
    ctrl.store().save_profile(&other).await.unwrap();
    for session in &sessions {
        f.pins.pin_if_absent(session, a).await.unwrap();
    }
    ctrl.observe_quota(
        &req,
        a,
        quota(100),
        QuotaUpdateKind::AuthoritativeFull,
        true,
    )
    .await
    .unwrap();
    let (_id, _pin) = ctrl
        .acquire_pinned_session(&req, &sessions[0], true)
        .await
        .unwrap();
    let (winner, _guard) = ctrl
        .select_and_pin_new_session(&req, &pending, Some(a), true)
        .await
        .unwrap();
    assert_eq!(winner, b);
    assert!(
        matches!(observed.events.lock().unwrap().as_slice(),[Event::SessionPinnedAccountExhausted{failover_headroom_available:true,..},Event::AccountFailoverTriggered{from_profile_id,to_profile_id,..}] if *from_profile_id==a && *to_profile_id==b)
    );
    {
        let mut pinned = observed.local.lock().unwrap();
        assert_eq!(pinned.len(), 2);
        assert_eq!(pinned[0].0, sessions[0]);
        assert_eq!(pinned[1].0.session_id.as_str(), "parent");
        assert!(
            pinned
                .iter()
                .all(|(_, body)| body.contains("failover_headroom_available=true"))
        );
        pinned.clear();
    }
    ctrl.observe_quota(
        &req,
        b,
        quota(100),
        QuotaUpdateKind::AuthoritativeFull,
        true,
    )
    .await
    .unwrap();
    let human = f.record("no-capacity", None).await;
    let Err(ControllerError::Selection(refusal)) = ctrl
        .select_and_pin_new_session(&req, &human, None, true)
        .await
    else {
        panic!("selected a profile outside the exhausted scope")
    };
    let refusal = format_selection_refusal(&f.scope, &refusal, None);
    assert!(refusal.contains("time_until_earliest_reset_ms=200000"));
    {
        let local = observed.local.lock().unwrap();
        assert_eq!(local.len(), sessions.len() + 1);
        for session in &sessions {
            assert_eq!(
                local.iter().filter(|(target, _)| target == session).count(),
                1
            );
        }
        let (target, body) = local
            .iter()
            .find(|(t, _)| t.session_id.as_str() == "parent")
            .unwrap();
        assert_eq!(target.session_id.as_str(), "parent");
        assert!(body.contains("episode_id=") && body.contains("earliest_reset_at_ms=200100"));
        assert!(
            body.contains("profile-3") && body.contains("profile-4") && !body.contains("profile-5")
        );
        assert!(body.starts_with(&refusal));
        assert_eq!(
            observed.human.lock().unwrap().as_slice(),
            std::slice::from_ref(body)
        );
        let writes = observed.writes.lock().unwrap();
        assert_eq!(writes.len(), 2);
        for name in ["offline", "remote"] {
            assert!(writes.iter().any(|w| w.to.session_id.as_str() == name
                && w.body == PostText::try_from(body.clone()).unwrap()));
        }
    }
    drop(runtime);
    let restarted = f.runtime(dispatch()).await;
    let ctrl = restarted.controller();
    for (id, used) in [(a, 100), (b, 100), (b, 100), (a, 1), (a, 100)] {
        ctrl.observe_quota(
            &req,
            id,
            quota(used),
            QuotaUpdateKind::AuthoritativeFull,
            false,
        )
        .await
        .unwrap();
    }
    let events = observed.events.lock().unwrap();
    assert!(
        matches!(&events[2..],[Event::AllAccountsExhausted{episode_id:first,..},Event::AllAccountsExhausted{episode_id:second,..},Event::PoolRecovered{episode_id:recovered,..},Event::AllAccountsExhausted{episode_id:third,..}] if first!=second && second==recovered && second!=third)
    );
    assert_eq!(
        observed.local.lock().unwrap().len(),
        3 * (sessions.len() + 1)
    );
    assert_eq!(observed.writes.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn persisted_weekly_floor_changes_new_session_selection() {
    let f = Fixture::new().await;
    let runtime = Arc::new(f.runtime(Events::default()).await);
    let pool = f.pool(&runtime);
    let ctrl = runtime.controller();
    let request = f.request(&[]);
    let first = f.profile(3);
    let second = f.profile(4);
    for profile in [&first, &second] {
        ctrl.store().save_profile(profile).await.unwrap();
    }
    ctrl.observe_quota(
        &request,
        first.profile_id,
        quota(89),
        QuotaUpdateKind::AuthoritativeFull,
        true,
    )
    .await
    .unwrap();
    ctrl.set_weekly_floor(first.profile_id, Some(1200))
        .await
        .unwrap();
    let s = f.record("with-floor", None).await;
    let selected = pool.create(&s).await.unwrap().profile;
    assert_eq!(selected, second.profile_id);
    ctrl.set_admin_status(second.profile_id, ProfileAdminStatus::Disabled)
        .await
        .unwrap();
    let other = f.record("after-clear", None).await;
    let refusal = pool.create(&other).await.err().unwrap().to_string();
    assert!(refusal.contains("weekly quota floor"), "{refusal}");
    assert!(refusal.contains("has no allowance left"), "{refusal}");
    ctrl.set_weekly_floor(first.profile_id, None).await.unwrap();
    let selected = pool.create(&other).await.unwrap().profile;
    assert_eq!(selected, first.profile_id);
}

#[tokio::test]
async fn a_stopped_admission_refuses_exhaustion_delivery_without_writing() {
    let fixture = Fixture::new().await;
    let sender = fixture.record("sending", None).await;
    let parent = fixture.record("parent", None).await;
    let admission = Arc::new(Observations::default());
    let transport = Arc::new(Observations::default());
    let delivery = MessageUnitExhaustionDelivery::new(admission.clone(), transport.clone());
    let notice = RenderedExhaustionNotice {
        id: switchboard_account_controller::ExhaustionNoticeId::Pool(ExhaustionEpisodeId::new_v7(
            2, [1; 10],
        )),
        observed_at_ms: 2,
        scope: fixture.scope.clone(),
        earliest_reset_at_ms: None,
        time_until_earliest_reset_ms: None,
        summary_text: "account allowance".to_owned(),
    };
    delivery.deliver(&sender, &parent, &notice).await.unwrap();
    drop(admission);
    assert_eq!(
        delivery.deliver(&sender, &parent, &notice).await,
        Err(AdapterPortError::Unavailable)
    );
    assert_eq!(transport.writes.lock().unwrap().len(), 1);
}
