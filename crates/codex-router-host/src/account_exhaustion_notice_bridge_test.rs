#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use std::sync::atomic::{AtomicU32, Ordering};
use switchboard_account_contracts::AccountRouterHookPort;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AccountRouterHookEventId, CredentialClass,
    ExhaustionEpisodeId, ExhaustionScope,
};
use switchboard_account_controller::ExhaustionDispatch;

struct Local(Arc<AtomicU32>);
impl ExhaustionRoutes for Local {
    async fn parent_of(&self, delegate: &SessionRef) -> Result<DelegateParent, Error> {
        let mut parent = delegate.clone();
        if delegate.session_id.as_str() != "self" {
            parent.session_id = "parent".parse().unwrap()
        }
        Ok(DelegateParent::Session(parent))
    }
    async fn local(&self, parent: &SessionRef, _: &RenderedExhaustionNotice) -> LocalDelivery {
        assert_eq!(parent.session_id.as_str(), "parent");
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            LocalDelivery::Failed
        } else {
            LocalDelivery::Delivered
        }
    }
    async fn remote(
        &self,
        _: &SessionRef,
        _: &SessionRef,
        _: &RenderedExhaustionNotice,
    ) -> Result<(), Error> {
        panic!("unexpected fallback")
    }
    fn human(&self, _: &SessionRef, _: &RenderedExhaustionNotice) {
        panic!("unexpected human")
    }
    fn observe(&self, _: &Event) {}
}

#[tokio::test]
async fn never_routes_to_self_retries_failure_and_forgets_recovered_episodes() {
    let attempts = Arc::new(AtomicU32::default());
    let key = String::from(AccountProfileId::new_v7(1, [2; 10]));
    let scope = ExhaustionScope {
        harness: AccountHarnessKind::Codex,
        machine_id: key.parse().unwrap(),
        eligibility: CredentialClass::Personal {
            owner_person_id: key.parse().unwrap(),
        },
    };
    let dispatch = ExhaustionDispatch::new(scope.machine_id.clone(), Local(attempts.clone()));
    let episode_id = ExhaustionEpisodeId::new_v7(1, [3; 10]);
    let event_id = AccountRouterHookEventId::new_v7(1, [4; 10]);
    let event = Event::AllAccountsExhausted {
        event_id,
        episode_id,
        scope: scope.clone(),
        per_profile_breakdowns: vec![],
        load_snapshot: vec![],
        earliest_reset_at_ms: None,
        time_until_earliest_reset_ms: None,
        affected_sessions: ["self", "child"]
            .map(|s| SessionRef {
                machine_id: scope.machine_id.clone(),
                session_id: s.parse().unwrap(),
            })
            .to_vec(),
        observed_at_ms: 1,
    };
    assert!(dispatch.emit(event.clone()).await.is_err());
    for _ in 0..2 {
        dispatch.emit(event.clone()).await.unwrap();
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    dispatch
        .emit(Event::PoolRecovered {
            event_id,
            episode_id,
            scope,
            healthy_count: 1,
            observed_at_ms: 2,
        })
        .await
        .unwrap();
    dispatch.emit(event).await.unwrap();
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
}

#[test]
fn message_ids_are_stable_per_episode_sender_and_parent() {
    let key = String::from(AccountProfileId::new_v7(1, [1; 10]));
    let scope = ExhaustionScope {
        machine_id: key.parse().unwrap(),
        harness: AccountHarnessKind::Codex,
        eligibility: CredentialClass::Personal {
            owner_person_id: key.parse().unwrap(),
        },
    };
    let session = |id: &str| SessionRef {
        machine_id: scope.machine_id.clone(),
        session_id: id.parse().unwrap(),
    };
    let mut notice = RenderedExhaustionNotice {
        episode_id: ExhaustionEpisodeId::new_v7(10, [1; 10]),
        observed_at_ms: 10,
        scope: scope.clone(),
        earliest_reset_at_ms: None,
        time_until_earliest_reset_ms: None,
        summary_text: "exhausted".into(),
    };
    let id = |from: &str, to: &str, notice: &RenderedExhaustionNotice| {
        notice_request_id(&session(from), &session(to), notice).unwrap()
    };
    let original = id("a", "bc", &notice);
    assert_eq!(original, id("a", "bc", &notice));
    assert_ne!(original, id("ab", "c", &notice));
    assert_ne!(original, id("a", "other", &notice));
    assert_ne!(original, id("other", "bc", &notice));
    assert_eq!(
        uuid::Uuid::parse_str(original.as_str())
            .unwrap()
            .get_version_num(),
        7
    );
    notice.episode_id = ExhaustionEpisodeId::new_v7(10, [2; 10]);
    assert_ne!(original, id("a", "bc", &notice));
}

#[tokio::test]
async fn claude_can_deliver_after_codex_fails_without_masking_a_missing_terminal() {
    for codex in [Answer::Failed, Answer::Kept, Answer::NotKnown] {
        assert!(matches!(
            deliver_to_terminals(codex, std::future::ready(Answer::Received)).await,
            LocalDelivery::Delivered
        ));
        assert!(matches!(
            deliver_to_terminals(codex, std::future::ready(Answer::NotHere)).await,
            LocalDelivery::Failed
        ));
    }
    assert!(matches!(
        deliver_to_terminals(Answer::Received, async { panic!("already delivered") }).await,
        LocalDelivery::Delivered
    ));
    assert!(matches!(
        deliver_to_terminals(Answer::NotHere, std::future::ready(Answer::NotHere)).await,
        LocalDelivery::NotHere
    ));
}
