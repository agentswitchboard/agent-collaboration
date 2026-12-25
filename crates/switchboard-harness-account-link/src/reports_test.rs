use super::*;
use central_link_protocol::harness_accounts_mac_rpc::{
    RegisterMachineHandoffKeyReply, ReportMachineOnboardingChallengeReply,
    ReportWorkspaceExtensionProjectionReply, SettleMachineOnboardingCeremonyReply,
};
#[test]
fn deadlines_and_faults_back_off_but_lost_carriers_wait_for_registration() {
    assert_eq!(
        (0..7).map(|i| backoff(i).as_secs()).collect::<Vec<_>>(),
        [1, 2, 4, 8, 15, 15, 15]
    );
    for ending in [
        Outcome::<()>::AnswerLost(CallEnding::Deadline),
        Outcome::NotReached(CallNotReached::LaneFull),
        Outcome::RefusedByCentral(LinkCallRefusal::CentralFault),
    ] {
        assert!(matches!(classify(ending), Delivery::Retry));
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
