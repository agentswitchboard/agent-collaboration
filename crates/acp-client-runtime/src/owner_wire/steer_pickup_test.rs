use super::{
    DispatchAuthorization, DispatchResult, Pickup, Pickups, TransportRun, TurnId, WireOutcome,
    WorkReply,
};
use crate::owner_session_setting::tests::ConnectionCatalogueBehavior;
use crate::owner_wire::{
    ResponseKind, concurrent_prompt_turns::ConcurrentPromptTurns, output_stop_tests::ReplyRecorder,
};
use std::sync::Arc;
use switchboard_harness_contracts::{
    AuthorizationTarget, InputId, OwnerIncarnation, SessionGeneration, SteerIdlePolicy,
};
use tokio::sync::oneshot;
use uuid::Uuid;

#[test]
fn a_queued_extension_waits_for_its_turns_echo_or_loss() {
    let run = TransportRun {
        incarnation: OwnerIncarnation(Uuid::from_u128(0x019f0000_0000_7000_8000_000000000001)),
        generation: SessionGeneration::from_number(1),
    };
    let turn = TurnId(Uuid::from_u128(0x019f0000_0000_7000_8000_000000000002));
    let other = TurnId(Uuid::from_u128(0x019f0000_0000_7000_8000_000000000003));
    for reply in [
        serde_json::json!({"outcome":"queued"}),
        serde_json::json!({"outcome":"injected","queued":true}),
    ] {
        for (early, loss) in [
            (true, None),
            (false, None),
            (false, Some(Some(turn))),
            (false, Some(None)),
        ] {
            let registry = Arc::new(Pickups::default());
            let pickup = Pickup::new(registry.clone(), run, turn, "notice".to_owned());
            let authorization = DispatchAuthorization {
                incarnation: run.incarnation,
                run: run.generation,
                input_id: InputId::new("notice-input").unwrap(),
                authorization_seq: 1,
                target: AuthorizationTarget::ExistingTurn { turn },
            };
            let (send, mut receive) = oneshot::channel();
            pickup.sent();
            if early {
                registry.echo(run, turn, "notice");
            }
            let response = ResponseKind::Steer {
                authorization: authorization.clone(),
                idle: SteerIdlePolicy::Refuse,
                completion: Box::new(ReplyRecorder(send)),
                wire: crate::SteerWire::RouterExtension,
                pickup: Some(pickup),
            };
            response.complete(
                Some(Ok(reply.clone())),
                false,
                &ConnectionCatalogueBehavior,
                &ConcurrentPromptTurns::default(),
            );
            if !early {
                registry.echo(run, other, "notice");
                registry.echo(run, turn, "unrelated");
                assert!(matches!(
                    receive.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
                if let Some(lost) = loss {
                    registry.end(run, lost);
                } else {
                    registry.echo(run, turn, "notice");
                }
            }
            let WorkReply::Dispatch(actual) = receive.try_recv().unwrap() else {
                panic!("missing dispatch")
            };
            let expected = if loss.is_some() {
                DispatchResult::SteerNeedsPrompt(authorization)
            } else {
                DispatchResult::SteerFinished {
                    authorization,
                    outcome: WireOutcome::Confirmed(()),
                }
            };
            assert_eq!(actual, expected);
            assert!(registry.entries().is_empty());
        }
    }
}
