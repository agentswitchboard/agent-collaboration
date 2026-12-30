//! Exercise the exact writer lock with one real bounded queue and a controlled peer.
use super::*;
use crate::{process::Outbound, protocol::Reply};
use router_clock::ManualClock;
use switchboard_harness_contracts::{
    AuthorizationTarget, ConnectionEpoch, OwnerInputEvidence, SlotEvidence,
};
use switchboard_harness_shared_mechanics::{CarrierReceiver, reply_carrier};
use tokio::sync::mpsc;

struct Race {
    provider: ClaudeSdkProvider<()>,
    binding: ClaudeSdkOwnerBinding<()>,
    outgoing: mpsc::Receiver<Outbound>,
    completed: CarrierReceiver<DispatchAuthorization, Reply>,
    run: TransportRun,
}
impl Race {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
        let provider = ClaudeSdkProvider::new(
            ProviderConfig {
                launch: Launch {
                    node: "node".into(),
                    sdk: "unused".into(),
                    clear_environment: true,
                    environment: Default::default(),
                },
                clock: clock.clone(),
                retirement: CancellationToken::new(),
                tasks: TaskTracker::new(),
                approvals: Arc::new(|| None),
                setup: Arc::new(|_| json!({})),
                authorize_elevation: Arc::new(|_| false),
                authorize_full_access: Arc::new(|_| false),
            },
            Arc::new(|_: &()| None),
        );
        let address = OwnerAddress {
            incarnation: OwnerIncarnation(Uuid::now_v7()),
            connection_epoch: ConnectionEpoch(Uuid::now_v7()),
        };
        let binding = ClaudeSdkOwnerBinding {
            binding: provider.binding.clone(),
            owner: Arc::new(Owner {
                config: provider.config.clone(),
                address,
                state: provider.state.clone(),
                table: Default::default(),
                stop: provider.config.retirement.child_token(),
                restorations: Default::default(),
            }),
        };
        let run = binding.owner.run(SessionGeneration::from_number(1));
        let (writer, outgoing) = Writer::test_channel(clock);
        let (completions, completed) = reply_carrier();
        let settings = serde_json::from_value(
            json!({"model":"sonnet","permissionMode":"plan","sessionId":"session","models":[]}),
        )
        .unwrap();
        {
            let mut state = locked(&provider.state);
            assert_eq!(
                state.ledger.open_run(run, "session".into()),
                RunOpening::Opened
            );
            assert!(state.ledger.activate_run(run));
            state.routes.insert(
                run,
                Route {
                    completions,
                    writer,
                    settings,
                    stop: CancellationToken::new(),
                    scope: None,
                    pending: BTreeMap::new(),
                },
            );
        }
        Self {
            provider,
            binding,
            outgoing,
            completed,
            run,
        }
    }
    fn key(&self) -> DispatchAuthorization {
        DispatchAuthorization {
            incarnation: self.run.incarnation,
            run: self.run.generation,
            input_id: InputId::generate(),
            authorization_seq: 1,
            target: AuthorizationTarget::Session,
        }
    }
    fn offer(&self) -> DispatchAuthorization {
        let key = self.key();

        // Keep the receiver through reservation; work custody is observed via the actual writer queue.
        let (work, replies) = reply_carrier::<(), WorkReply>();
        let reply = work.reserve_inline(()).unwrap();
        assert_eq!(
            self.binding.offer_setting(
                key.clone(),
                ProviderSettingKind::Model,
                SettingValueId("haiku".into()),
                Box::new(reply)
            ),
            Ok(SettingOffer::Offered)
        );
        drop(replies);
        key
    }
    fn hand_over(&self, key: &DispatchAuthorization) -> Result<DispatchResult, HandOverRefusal> {
        self.binding.hand_over(key, &mut || true)
    }
    fn close(&self) -> RunAttempt<CloseAttempt> {
        let attempt = RunAttempt {
            generation: self.run.generation,
            attempt: CloseAttempt(Uuid::now_v7()),
        };
        let (tx, _receiver) = reply_carrier::<(), CloseFact>();
        self.binding
            .close(attempt, Box::new(tx.reserve_inline(()).unwrap()))
            .unwrap();
        attempt
    }
}

#[tokio::test]
async fn close_before_hand_over_revokes_and_only_the_exact_readmission_reopens() {
    let mut race = Race::new();
    let key = race.offer();
    let close = race.close();
    let Outbound(request, reply) = race.outgoing.try_recv().unwrap();
    assert!(matches!(request.method, Method::Close));
    assert_eq!(
        race.hand_over(&key),
        Ok(DispatchResult::DefinitelyUnsent(key))
    );
    assert!(race.outgoing.try_recv().is_err());
    let _ = reply.send(Err(BridgeError::Refused("test refusal".into())));
    race.binding.admit_again(RunAttempt {
        generation: race.run.generation,
        attempt: CloseAttempt(Uuid::now_v7()),
    });
    assert!(
        locked(&race.provider.state)
            .ledger
            .closing_marker(race.run)
            .is_some()
    );
    race.binding.admit_again(close);
    let replacement = race.offer();
    assert_eq!(
        race.hand_over(&replacement),
        Ok(DispatchResult::Taken(replacement))
    );
    assert!(matches!(
        race.outgoing.try_recv().unwrap().0.method,
        Method::SetSetting
    ));
}
#[tokio::test]
async fn writer_pressure_and_shutdown_leave_the_offer_recoverable() {
    let mut race = Race::new();
    let first = race.offer();
    assert_eq!(race.hand_over(&first), Ok(DispatchResult::Taken(first)));
    let blocked = race.offer();
    assert_eq!(
        race.binding
            .hand_over(&blocked, &mut || panic!("writer not reserved")),
        Err(HandOverRefusal::WriterFull)
    );
    race.outgoing.close();
    assert_eq!(
        race.hand_over(&blocked),
        Err(HandOverRefusal::WriterStopped)
    );
    assert_eq!(
        race.binding.take_back(&blocked),
        Ok(DispatchResult::Revoked(blocked.clone()))
    );
    assert_eq!(
        race.hand_over(&blocked),
        Ok(DispatchResult::DefinitelyUnsent(blocked))
    );
}
#[tokio::test]
async fn taken_survives_take_back_close_and_owner_loss_without_another_send() {
    let mut race = Race::new();
    let key = race.offer();
    assert_eq!(race.hand_over(&key), Ok(DispatchResult::Taken(key.clone())));
    assert_eq!(
        race.binding.take_back(&key),
        Ok(DispatchResult::AlreadyTaken(key.clone()))
    );
    let outbound = race.outgoing.try_recv().unwrap();
    assert!(matches!(outbound.0.method, Method::SetSetting));
    let pending = race.offer();
    race.close();
    assert!(matches!(
        race.outgoing.try_recv().unwrap().0.method,
        Method::Close
    ));
    let evidence = race.provider.give_up_owner(
        key.incarnation,
        &[key.input_id.clone(), pending.input_id.clone()].into(),
    );
    assert_eq!(
        evidence[&key.input_id],
        OwnerInputEvidence::Taken {
            slots: vec![(key.clone(), SlotEvidence::Taken)]
        }
    );
    assert_eq!(
        evidence[&pending.input_id],
        OwnerInputEvidence::Withdrawn {
            slots: vec![(pending.clone(), SlotEvidence::Revoked)]
        }
    );
    assert_eq!(race.hand_over(&key), Ok(DispatchResult::AlreadyTaken(key)));
    assert!(race.outgoing.try_recv().is_err());
}
#[tokio::test]
async fn late_setting_reply_is_fenced_before_the_next_generation() {
    let mut race = Race::new();
    let key = race.offer();
    assert_eq!(race.hand_over(&key), Ok(DispatchResult::Taken(key)));
    let Outbound(_, reply) = race.outgoing.try_recv().unwrap();
    let old = race.run;
    let new = race.binding.owner.run(SessionGeneration::from_number(2));
    {
        let mut state = locked(&race.provider.state);
        state.ledger.retire_run(old);
        let route = state.routes.remove(&old).unwrap();
        state.ledger.open_run(new, "session".into());
        state.ledger.activate_run(new);
        state.routes.insert(new, route);
    }
    reply
        .send(Ok(json!({"applied":true,"value":"haiku"})))
        .unwrap();
    let late = race.completed.recv().await.unwrap();
    reader::settle_reply(&race.binding.owner, old, late);
    assert_eq!(
        locked(&race.provider.state).routes[&new].settings.model,
        "sonnet"
    );
}
#[tokio::test]
async fn final_authority_loss_does_not_reach_the_writer() {
    let mut race = Race::new();
    let key = race.offer();
    let owner = race.binding.owner.clone();
    assert_eq!(
        race.binding.hand_over(&key, &mut || {
            assert!(owner.state.try_lock().is_err());
            false
        }),
        Ok(DispatchResult::DefinitelyUnsent(key))
    );
    assert!(race.outgoing.try_recv().is_err());
}

#[tokio::test]
async fn setting_refusals_are_distinct_from_lost_replies() {
    for (error, refused) in [
        (
            BridgeError::Unauthorized("owner approval required".into()),
            true,
        ),
        (BridgeError::Refused("unsupported setting".into()), true),
        (BridgeError::OutcomeUnknown("disconnected".into()), false),
    ] {
        let mut race = Race::new();
        let key = race.key();
        let (work, mut replies) = reply_carrier::<(), WorkReply>();
        let reply = work.reserve_inline(()).unwrap();
        assert_eq!(
            race.binding.offer_setting(
                key.clone(),
                ProviderSettingKind::Mode,
                SettingValueId("plan".into()),
                Box::new(reply)
            ),
            Ok(SettingOffer::Offered)
        );
        assert_eq!(race.hand_over(&key), Ok(DispatchResult::Taken(key.clone())));
        let Outbound(request, response) = race.outgoing.recv().await.unwrap();
        assert!(matches!(request.method, Method::SetSetting));
        response.send(Err(error)).unwrap();
        reader::settle_reply(
            &race.binding.owner,
            race.run,
            race.completed.recv().await.unwrap(),
        );
        let outcome = replies.recv().await.unwrap().process(|(), result| result);
        let WorkReply::Dispatch(DispatchResult::SettingFinished {
            authorization,
            observation,
        }) = outcome
        else {
            panic!("missing setting reply")
        };
        assert_eq!(authorization, key);
        if refused {
            assert!(matches!(observation, SettingObservation::Refused { .. }));
        } else {
            assert!(matches!(observation, SettingObservation::Unknown));
        }
    }
}
