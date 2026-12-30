use super::*;
use central_link_protocol::harness_accounts_mac_rpc::{
    RegisterMachineHandoffKeyReply, ReportMachineOnboardingChallengeReply,
    ReportWorkspaceExtensionProjectionReply, SettleMachineOnboardingCeremonyReply,
};
#[test]
fn deadlines_and_faults_back_off_but_lost_carriers_wait_for_registration() {
    assert_eq!(
        (1..=5)
            .filter_map(backoff)
            .map(|pause| pause.as_secs())
            .collect::<Vec<_>>(),
        [1, 2, 4, 8]
    );
    for ending in [
        Outcome::<()>::AnswerLost(CallEnding::Deadline),
        Outcome::NotReached(CallNotReached::LaneFull),
        Outcome::RefusedByCentral(LinkCallRefusal::CentralFault),
    ] {
        assert!(matches!(classify(ending), Delivery::Retry(_)));
    }
    assert!(matches!(
        classify(Outcome::<()>::AnswerLost(CallEnding::TransportLost)),
        Delivery::Reconnect
    ));
    assert!(matches!(
        classify(Outcome::<()>::NotReached(CallNotReached::InvalidFrame)),
        Delivery::Stop
    ));
    assert!(matches!(
        classify(Outcome::<()>::RefusedByCentral(
            LinkCallRefusal::WrongTarget
        )),
        Delivery::Stop
    ));
}

#[tokio::test]
async fn challenge_key_settlement_and_sync_retry_interrupted_answers_on_the_same_link() {
    use router_clock::{ManualClock, RuntimeClock};
    use std::cell::Cell;
    async fn exercise<T: Clone>(answer: T) {
        let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().expect("clock"));
        let calls = Cell::new(0);
        let mut lost = false;
        let send = retry_on_link(
            &clock,
            || {
                let n = calls.get();
                calls.set(n + 1);
                let result = match n {
                    0 => Outcome::AnswerLost(CallEnding::Deadline),
                    1 => Outcome::RefusedByCentral(LinkCallRefusal::CentralFault),
                    _ => Outcome::Answered(answer.clone()),
                };
                std::future::ready((classify(result), n == 0))
            },
            &mut lost,
            tokio::sync::watch::channel(()).1,
            None,
        );
        let drive = async {
            for (index, seconds) in [(1, 1), (2, 2)] {
                let wait = Duration::from_secs(seconds);
                clock.not_due_check_now(clock.monotonic_now() + wait).await;
                assert_eq!(calls.get(), index);
                clock.advance(wait).expect("advance retry");
            }
        };
        let (result, ()) = tokio::join!(send, drive);
        assert!(matches!(result, Delivery::Reply(_)));
        assert!(lost);
        assert_eq!(calls.get(), 3);
        let mut unknown = false;
        let result = retry_on_link(
            &clock,
            || {
                calls.set(calls.get() + 1);
                std::future::ready((
                    classify(Outcome::<T>::RefusedByCentral(
                        LinkCallRefusal::NotPermitted,
                    )),
                    false,
                ))
            },
            &mut unknown,
            tokio::sync::watch::channel(()).1,
            None,
        )
        .await;
        assert!(matches!(result, Delivery::Stop));
        assert_eq!(calls.get(), 4);
    }
    exercise(RegisterMachineHandoffKeyReply::Accepted {}).await;
    exercise(ReportMachineOnboardingChallengeReply::Accepted {}).await;
    exercise(SettleMachineOnboardingCeremonyReply::Accepted {}).await;
    exercise(ReportWorkspaceExtensionProjectionReply::Accepted {}).await;
}

#[tokio::test]
async fn five_unanswered_attempts_then_silence_until_link_evidence() {
    use router_clock::{ManualClock, RuntimeClock};
    use std::cell::Cell;
    for reconnect in [false, true] {
        let clock = ManualClock::new("2030-01-01T00:00:00Z".parse().expect("clock"));
        let (traffic, _) = tokio::sync::watch::channel(());
        let (registered, _) = tokio::sync::watch::channel(None);
        let calls = Cell::new(0);
        let lost = &mut false;
        let mut send = Box::pin(retry_on_link(
            &clock,
            || {
                calls.set(calls.get() + 1);
                std::future::ready(if calls.get() <= 5 {
                    (Delivery::Retry("Central answer deadline expired"), true)
                } else {
                    (Delivery::Reply(7), false)
                })
            },
            lost,
            traffic.subscribe(),
            Some(registered.subscribe()),
        ));
        for (count, pause) in [(1, 1), (2, 2), (3, 4), (4, 8)] {
            let delay = Duration::from_secs(pause);
            tokio::select! {
                _ = &mut send => panic!("dropped an owed result"),
                () = clock.not_due_check_now(clock.monotonic_now()+delay) => {}
            }
            assert_eq!(calls.get(), count);
            clock.advance(delay).expect("backoff");
        }
        for _ in 0..2 {
            tokio::select! {biased; _ = &mut send => panic!("result lost"), () = std::future::ready(()) => {} }
            assert_eq!(calls.get(), 5);
            assert!(clock.active_waits().is_empty());
            clock
                .advance(Duration::from_secs(3600))
                .expect("silent hour");
        }
        if reconnect {
            registered.send_replace(None);
            assert!(matches!(send.await, Delivery::Reconnect));
            assert_eq!(calls.get(), 5);
        } else {
            traffic.send_replace(());
            assert!(matches!(send.await, Delivery::Reply(7)));
            assert_eq!(calls.get(), 6);
        }
        assert!(*lost);
    }
}
