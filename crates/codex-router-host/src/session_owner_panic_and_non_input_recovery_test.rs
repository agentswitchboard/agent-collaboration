//! Failure histories across the real owner mailbox, provider writer and store lane.
use super::*;
use crate::{
    ExternalProviderSupervisor,
    provider_test_support::{AcpFixtureScript, bind_scripted_provider},
    session_owner_preparation_fixture::ControllerPanic as Cut,
};
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderOperationKind as Operation,
    ProviderSettingName, ProviderSettingsFailureKind as Failure, ProviderSettingsSetRequest,
};
use provider_session_machines::{
    ProviderSettingKind as Kind, SessionGeneration,
    session_lifecycle_machine::{CloseAttempt, LoadAttempt, RestoreVia, SessionLifecycle},
    session_owner::{
        CloseOutcome, OwnerInput, PromptAdmission, RemoteEffect, RestoreDisposition,
        RestoreFailure, RestorePhase, RestoreResult, RevokeReason, RunAttempt,
        SessionOwnerCommand as Command, SessionOwnerRefusal, SessionOwnerReply as Reply,
        UnresolvedSettingSnapshot,
    },
    session_setting_machine::{SettingValueId, UnresolvedCause as Cause},
    session_turn_machine::TurnId,
};
use serde_json::{Value, json};
use session_event_model::{InputId, PreparedPrompt, PromptContent};
use switchboard_session_store::store_fixture::StoreFixture;
use switchboard_session_store_contracts::ProviderOperationAdmission;

struct Rig {
    store: StoreFixture<router_clock::ManualClock>,
    host: ExternalProviderSupervisor,
    target: SessionRef,
    door: Arc<SessionOwnerDoor>,
}

fn catalogue(model: &str) -> Value {
    json!({"configOptions":[
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,
            "options":[{"value":"old","name":"Old"},{"value":"new","name":"New"}]},
        {"id":"fast","name":"Fast","category":"model_config","type":"select","currentValue":"true",
            "options":[{"value":"false","name":"Off"},{"value":"true","name":"On"}]}
    ]})
}

fn load_script(script: AcpFixtureScript) -> AcpFixtureScript {
    script
        .expect_request("load", "session/load", json!({"sessionId":"recovery"}))
        .respond("load", catalogue("old"))
}

fn setter(script: AcpFixtureScript) -> AcpFixtureScript {
    script.expect_request(
        "change",
        "session/set_config_option",
        json!({"sessionId":"recovery"}),
    )
}

fn prompt_script(script: AcpFixtureScript) -> AcpFixtureScript {
    script
        .expect_request("prompt", "session/prompt", json!({}))
        .respond("prompt", json!({"stopReason":"end_turn"}))
}

impl Rig {
    async fn new(script: impl FnOnce(AcpFixtureScript) -> AcpFixtureScript) -> Self {
        let store = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
            chrono::DateTime::UNIX_EPOCH,
        )))
        .await;
        let target = store.record_session("recovery").await;
        let init = AcpFixtureScript::new().expect_request("init","initialize",json!({}))
            .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true},"sessionCapabilities":{"close":{}}},"agentInfo":{"name":"recovery","version":"1"}}));
        let (host, _) = bind_scripted_provider(
            store.binding.clone(),
            script(init).launch(),
            store.store.clone(),
            Arc::new(acp_provider_adapters::StandardAcpBehavior),
            store.clock.clone(),
        )
        .await
        .unwrap();
        // The fixture calls the mailbox directly, after normal admission would seed this binding.
        host.seed_binding_for_test(&store.binding).await;
        let door = host
            .fixture_owner_door_slot(&target.endpoint)
            .unwrap()
            .get()
            .unwrap()
            .clone();
        Self {
            store,
            host,
            target,
            door,
        }
    }

    fn owner(&self) -> Arc<SessionOwnerAddress> {
        self.host.session_owner_for(&self.target).unwrap()
    }

    async fn operation(&self, kind: Operation) -> Uuid {
        let id = Uuid::now_v7();
        let operation_id = OperationId::try_from(id.to_string()).unwrap();
        let mut store = self.store.store.lock().await;
        store
            .admit(ProviderOperationAdmission {
                operation_id: operation_id.clone(),
                operation_kind: kind,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: self.store.binding.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .unwrap();
        store
            .record_target(&operation_id, &self.target, 0)
            .await
            .unwrap();
        id
    }

    async fn restore(&self) -> Arc<SessionOwnerAddress> {
        let owner = self.owner();
        let id = self.operation(Operation::ConversationLoad).await;
        let record = self
            .store
            .store
            .lock()
            .await
            .session_record(&self.target)
            .await
            .unwrap()
            .unwrap();
        let result = owner
            .restore_explicit(id, RestoreVia::Load, Box::new(record))
            .await
            .unwrap();
        assert!(
            matches!(&result.reply, Reply::RestoreFinished(r) if matches!(r.disposition, RestoreDisposition::Restored { .. })),
            "{:?}",
            result.reply
        );
        owner
    }

    async fn set(&self, setting: ProviderSettingName, value: &str) -> Result<(), Failure> {
        self.host
            .settings_set(ProviderSettingsSetRequest {
                target: self.target.clone(),
                actor: self.target.clone().into(),
                setting,
                value: value.into(),
                full_access_approval_id: None,
            })
            .await
            .map(|_| ())
            .map_err(|failure| failure.kind)
    }

    async fn prompt(&self, owner: &SessionOwnerAddress) -> Reply {
        let input = prompt_input(owner, self.operation(Operation::ConversationPrompt).await);
        let result = owner
            .submit_input(input.clone(), content(), PromptAdmission::Direct)
            .await
            .unwrap();
        assert!(
            matches!(&result.reply, Reply::PromptCompleted {input:actual, ..}
            | Reply::InputUnsent {input:actual, ..} | Reply::InputFinished{input:actual,..} if *actual == input)
        );
        result.reply
    }

    async fn finish(&self) {
        self.door.preparation_fixture.assert_panics_consumed();
        self.host.shutdown().await.unwrap();
    }
}

fn generation(owner: &SessionOwnerAddress) -> SessionGeneration {
    let SessionLifecycle::Live { generation } = owner.snapshots().borrow().lifecycle else {
        panic!("expected a live owner")
    };
    generation
}

fn prompt_input(owner: &SessionOwnerAddress, operation: Uuid) -> OwnerInput {
    OwnerInput {
        generation: generation(owner),
        operation,
        input: InputId::generate(),
        turn: TurnId(Uuid::now_v7()),
    }
}

fn content() -> PreparedPrompt {
    PreparedPrompt::plain(vec![PromptContent::text("recovery".into()).unwrap()])
}

async fn close_during_panic(owner: &SessionOwnerAddress) {
    let id = Uuid::now_v7();
    let run = RunAttempt {
        generation: generation(owner),
        attempt: CloseAttempt(id),
    };
    owner.preparation_fixture.arm_panics(&[Cut::Close]);
    let answer = owner
        .settle(
            id,
            Command::Close {
                generation: run.generation,
                attempt: run.attempt,
            },
        )
        .await
        .unwrap();
    assert!(!answer.saved);
    assert_eq!(
        answer.reply,
        Reply::CloseFinished {
            run,
            outcome: CloseOutcome::OutcomeUnknown
        }
    );
}

async fn assert_gated(owner: &SessionOwnerAddress) {
    let snapshot = owner.snapshots().borrow().clone();
    assert!(snapshot.settings_block_input);
    assert_eq!(
        snapshot.unresolved_settings[&Kind::Model].cause,
        Cause::OutcomeUnknown
    );
    let failure = owner
        .admit(Command::Prompt {
            input: prompt_input(owner, Uuid::now_v7()),
            admission: PromptAdmission::Direct,
        })
        .await
        .unwrap_err();
    assert!(matches!(
        failure,
        OwnerDoorError::Refused {
            rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::SettingsUnresolved),
            ..
        }
    ));
    let failure = owner
        .admit(Command::AcceptSettings {
            generation: generation(owner),
        })
        .await
        .unwrap_err();
    assert_unknown_refusal(failure);
    assert!(owner.snapshots().borrow().settings_block_input);
}

fn assert_unknown_refusal(error: OwnerDoorError) {
    use provider_session_machines::session_setting_machine::SessionSettingRefusal;
    use state_machine_core::{RefusalTag, TransitionError};
    let OwnerDoorError::Refused {
        rejection:
            SessionOwnerRejection::Refused(SessionOwnerRefusal::Cell(TransitionError::Domain(reason))),
        ..
    } = error
    else {
        panic!("unexpected acceptance error: {error:?}")
    };
    assert_eq!(
        reason.refusal_tag(),
        SessionSettingRefusal::OutcomeUnknown.refusal_tag()
    );
}

fn assert_seed_receipts(owner: &SessionOwnerAddress, snapshot: &SessionSnapshot) {
    let queued = owner.calls_for_test().seeded_setting_holds();
    let attempts = queued
        .settings
        .values()
        .map(|seed| seed.attempt.0)
        .chain(queued.keep_fast_off.map(|attempt| attempt.0))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(snapshot.applied_setting_seeds, attempts);
}

async fn pre_ack_setting(taken: bool, double: bool) {
    let rig = Rig::new(|script| {
        let loaded = load_script(script);
        let script = if taken { setter(loaded) } else { loaded };
        let restored = load_script(script);
        if taken {
            setter(restored).respond("change", catalogue("new"))
        } else {
            restored
        }
    })
    .await;
    let old = rig.restore().await;
    let fixture = &old.preparation_fixture;
    fixture.arm_panics(&[if taken {
        Cut::AfterTake
    } else {
        Cut::BeforeTake
    }]);
    if double {
        fixture.arm_panics(&[Cut::Rebase]);
    }
    // Poll the dropped admission ack before recovery reads the caller map.
    let (entered, release) = fixture.pause_before_recovery();
    let change = rig.set(ProviderSettingName::Model, "new");
    tokio::pin!(change);
    let early = tokio::select! {
        reached = entered => {
            reached.unwrap();
            futures_util::poll!(&mut change)
        }
        result = &mut change => std::task::Poll::Ready(result),
    };
    let retained = early.is_pending();
    release.send(()).unwrap();
    let answer = match early {
        std::task::Poll::Ready(result) => result,
        std::task::Poll::Pending => change.await,
    };
    assert_eq!(
        answer,
        Err(if taken {
            Failure::OutcomeUnknown
        } else {
            Failure::Unavailable
        })
    );
    fixture
        .expect_replacements(if double { 2 } else { 1 })
        .await;
    let successor = rig.owner();
    assert_ne!(
        old.registered_for_test().address,
        successor.registered_for_test().address
    );
    assert!(matches!(
        successor.snapshots().borrow().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let live = rig.restore().await;
    if taken {
        assert_gated(&live).await;
        assert_eq!(rig.set(ProviderSettingName::Model, "new").await, Ok(()));
    }
    assert!(!live.snapshots().borrow().settings_block_input);
    assert!(live.snapshots().borrow().unresolved_settings.is_empty());
    assert!(retained, "setting returned before recovery");
    rig.finish().await;
}

#[tokio::test]
async fn pre_ack_unsent_setting_is_unavailable() {
    pre_ack_setting(false, false).await;
}

#[tokio::test]
async fn pre_ack_taken_setting_holds_until_fresh_set() {
    pre_ack_setting(true, false).await;
}

#[tokio::test]
async fn second_panic_before_seed_publication_preserves_hold() {
    pre_ack_setting(true, true).await;
}

async fn preserved_setting(definite: bool, repeat: bool) {
    let rig = Rig::new(|script| {
        let initial = setter(load_script(script)).respond(
            "change",
            if definite {
                catalogue("old")
            } else {
                json!({})
            },
        );
        let mut script = load_script(initial);
        if repeat {
            script = load_script(script);
        }
        if !definite {
            script = setter(script).respond("change", catalogue("new"));
        }
        let mut restored = load_script(script);
        if !definite {
            restored = restored
                .expect_request(
                    "reapply-model",
                    "session/set_config_option",
                    json!({"sessionId":"recovery","configId":"model","value":"new"}),
                )
                .respond("reapply-model", catalogue("new"));
        }
        prompt_script(restored)
    })
    .await;
    let mut owner = rig.restore().await;
    let (key, cause) = if definite {
        assert_eq!(
            rig.set(ProviderSettingName::Fast, "off").await,
            Err(Failure::ProviderRejected)
        );
        (Kind::Fast, Cause::DefiniteFailure)
    } else {
        assert_eq!(
            rig.set(ProviderSettingName::Model, "new").await,
            Err(Failure::OutcomeUnknown)
        );
        (Kind::Model, Cause::OutcomeUnknown)
    };
    let observed = owner.snapshots().borrow().unresolved_settings[&key]
        .observed
        .clone();
    if definite {
        assert_eq!(observed, SettingValueId("on".into()));
    }
    for _ in 0..=usize::from(repeat) {
        close_during_panic(&owner).await;
        let replacement = rig.owner();
        assert_ne!(
            replacement.registered_for_test().address,
            owner.registered_for_test().address
        );
        owner = rig.restore().await;
        let snapshot = owner.snapshots().borrow().clone();
        assert_eq!(snapshot.settings_block_input, !definite);
        assert_eq!(
            snapshot.unresolved_settings[&key],
            UnresolvedSettingSnapshot {
                cause,
                observed: observed.clone()
            }
        );
        assert_eq!(snapshot.applied_setting_seeds.len(), 1);
    }
    if definite {
        owner
            .admit(Command::AcceptSettings {
                generation: generation(&owner),
            })
            .await
            .unwrap();
    } else {
        assert_gated(&owner).await;
        rig.set(ProviderSettingName::Model, "new").await.unwrap();
    }
    assert!(owner.snapshots().borrow().unresolved_settings.is_empty());
    close_during_panic(&owner).await;
    let next = rig.restore().await;
    assert!(next.snapshots().borrow().unresolved_settings.is_empty());
    if !definite {
        use provider_session_machines::session_owner::ObservedSetting;
        let snapshot = next.snapshots().borrow().clone();
        let model = &snapshot.settings[&Kind::Model];
        assert_eq!(
            model.value,
            ObservedSetting::Confirmed(SettingValueId("new".into()))
        );
        assert_eq!(model.cause, None);
    }
    assert!(matches!(
        rig.prompt(&next).await,
        Reply::PromptCompleted { .. }
    ));
    rig.finish().await;
}

#[tokio::test]
async fn accepted_definite_failure_is_not_resurrected() {
    preserved_setting(true, false).await;
}

#[tokio::test]
async fn repeated_failure_keeps_unknown_only_until_set() {
    preserved_setting(false, true).await;
}

#[tokio::test]
async fn concurrent_taken_and_queued_settings_keep_the_taken_hold() {
    let rig = Rig::new(|script| load_script(setter(load_script(script)))).await;
    let old = rig.restore().await;
    old.preparation_fixture.arm_panics(&[Cut::Queued]);
    let first = rig.set(ProviderSettingName::Model, "new");
    tokio::pin!(first);
    let mut snapshots = old.snapshots();
    tokio::select! {
        early = &mut first => panic!("setter returned before queue: {early:?}"),
        entered = snapshots.wait_for(|s|s.setting_in_progress) => {drop(entered.unwrap());}
    }
    assert_eq!(
        rig.set(ProviderSettingName::Model, "new").await,
        Err(Failure::Unavailable)
    );
    assert_eq!(first.await, Err(Failure::OutcomeUnknown));
    let restored = rig.restore().await;
    assert_gated(&restored).await;
    rig.finish().await;
}

#[tokio::test]
async fn unreplaced_owner_and_both_guard_panics_release_waiters_as_unknown() {
    for stop in [None, Some(Cut::Recovery), Some(Cut::Settlement)] {
        let rig = Rig::new(load_script).await;
        let owner = rig.restore().await;
        let fixture = &owner.preparation_fixture;
        fixture.arm_panics(&[Cut::BeforeTake]);
        if let Some(cut) = stop {
            fixture.arm_panics(&[cut]);
        } else {
            fixture.refuse_next_replacement();
        }
        assert_eq!(
            rig.set(ProviderSettingName::Model, "new").await,
            Err(Failure::OutcomeUnknown)
        );
        owner.wait_for_recovery_replies().await;
        rig.finish().await;
    }
}

fn assert_retired(result: RestoreResult, run: RunAttempt<LoadAttempt>) {
    assert_eq!(
        result,
        RestoreResult {
            mode_reason: None,
            not_restored: Default::default(),
            attempt: run,
            phase: RestorePhase::Attempted,
            disposition: RestoreDisposition::Retired {
                failure: RestoreFailure::OutcomeUnknown,
                remote: RemoteEffect::Unknown
            },
            observed: BTreeMap::new(),
            replay: None,
        }
    );
}

async fn lost_restore(cut: Cut, followers: usize) {
    let rig = Rig::new(|script| {
        if cut == Cut::ReadSetup {
            script
        } else {
            load_script(script)
        }
    })
    .await;
    histories::restore_with_followers(&rig, &rig.owner(), followers, Some(cut)).await;
    rig.finish().await;
}

#[tokio::test]
async fn restore_lost_before_ack_retires_dependents() {
    lost_restore(Cut::ReadSetup, 2).await;
}

#[tokio::test]
async fn unpublished_dependent_wake_is_recovered() {
    lost_restore(Cut::Dependent, 2).await;
}

#[tokio::test]
async fn unpublished_restore_wake_is_recovered() {
    lost_restore(Cut::Reply, 2).await;
}

#[path = "session_owner_recovery_histories_test.rs"]
mod histories;

#[cfg(test)]
#[path = "session_owner_recovery_pbt_test.rs"]
mod lifecycle;
