//! A delayed owner must use the identity announced for the live turn.
use super::{fixture::id, wire_fixture::*};
use serde_json::json;
use switchboard_harness_contracts::{
    ActivationSetup, ApprovalLeaseRefusalReason, ExactTurn, LifecycleFact, ObservedRunActivity,
    ObservedTurnApprovalLeaseRefusal, OpeningFact, TransportRun, TurnId,
};

impl Rig {
    pub async fn load_running(&mut self) -> Peer {
        let opened = self.open(true);
        let mut peer = self.accept().await;
        peer.resume().await;
        peer.history(vec![active()], vec![]).await;
        let OpeningFact::Restored { run, .. } = opened.await.unwrap() else {
            panic!("no restore")
        };
        self.activate(&mut peer, ActivationSetup::Restored(run))
            .await;
        self.activity(ObservedRunActivity::Running).await;
        let observed = self.requested_turn().await;
        self.observe_as(observed);
        peer
    }
    pub async fn requested_turn(&mut self) -> TurnId {
        let Some(LifecycleFact::ObservedTurnLeaseRequested { run, turn }) =
            self.observations.recv().await
        else {
            panic!("missing observed turn identity")
        };
        assert_eq!(run, generation());
        turn
    }
    async fn activity(&mut self, expected: ObservedRunActivity) {
        assert!(
            matches!(self.observations.recv().await, Some(LifecycleFact::ObservedActivity {run, activity}) if activity == expected && run == generation())
        );
    }
    async fn queued_turns(&mut self) -> (TurnId, TurnId) {
        self.activity(ObservedRunActivity::Running).await;
        let first = self.requested_turn().await;
        self.activity(ObservedRunActivity::Idle).await;
        self.activity(ObservedRunActivity::Running).await;
        let second = self.requested_turn().await;
        assert_ne!(first, second);
        (first, second)
    }
    fn reject_stale(&self, turn: TurnId) {
        let exact = ExactTurn {
            run: TransportRun {
                incarnation: owner().incarnation,
                generation: generation(),
            },
            turn,
        };
        assert!(matches!(
            self.binding
                .install_approval_lease_for_observed_turn(exact, ()),
            Err(ObservedTurnApprovalLeaseRefusal(
                ApprovalLeaseRefusalReason::ContextUnavailable
            ))
        ));
    }
}

#[tokio::test]
async fn idle_refuses_a_late_lease_before_the_next_turn_starts() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":active()}}))
        .await;
    peer.send(completion()).await;
    peer.fence().await;
    rig.activity(ObservedRunActivity::Running).await;
    let first = rig.requested_turn().await;
    rig.activity(ObservedRunActivity::Idle).await;
    rig.reject_stale(first);
    rig.finish().await;
}

#[tokio::test]
async fn a_late_lease_for_a_completed_turn_cannot_admit_the_next_turns_request() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":active()}}))
        .await;
    peer.send(completion()).await;
    let next_native = id(11).to_string();
    let mut next = active();
    next["id"] = json!(next_native);
    peer.send(json!({"method":"turn/started","params":{"threadId":thread(),"turn":next}}))
        .await;
    let mut request = command();
    request["params"]["turnId"] = json!(next_native);
    peer.send(request).await;
    peer.fence().await;
    assert!(
        rig.admitted.try_recv().is_err(),
        "the first lease admitted the second turn"
    );

    let (first, second) = rig.queued_turns().await;
    rig.reject_stale(first);
    rig.observe_as(second);
    rig.reject_stale(first);
    let ask = rig.admitted.recv().await.unwrap();
    rig.approve(ask.waiting_request().clone());
    assert_eq!(
        peer.receive().await,
        json!({"id":0,"result":{"decision":"accept"}})
    );
    rig.finish().await;
}
