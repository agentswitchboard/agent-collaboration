//! Live settings are committed at hand-over and sent only on the next prompt.
use super::{
    fixture::{id, receipt},
    scripted::models,
    wire_fixture::{Peer, Rig, active, auth, completion, generation, owner, thread, turn},
};
use ProviderSettingKind as Kind;
use serde_json::json;
use session_event_model::{SkillSourceError, SkillView};
use switchboard_harness_contracts::*;
use tokio::sync::oneshot;

fn setup() -> OpenSetup {
    OpenSetup {
        requested_access: None,
        cwd: "/fixture".into(),
        work_roots: SessionWorkRoots::default(),
        scratch_folder: None,
        mcp_session_auth: None,
    }
}
fn create(requested: RequestedProviderSettings) -> OpenRequest {
    OpenRequest::Create {
        owner: owner(),
        attempt: CreateAttempt(id(5)),
        registration: CreateRegistration::Standalone,
        setup: setup(),
        requested,
    }
}

async fn change(rig: &mut Rig, seq: u64, kind: Kind, value: &str) -> SettingObservation {
    let authorization = auth(seq, AuthorizationTarget::Session);
    let (reply, result) = receipt();
    assert!(matches!(
        rig.binding.offer_setting(
            authorization.clone(),
            kind,
            SettingValueId(value.into()),
            reply
        ),
        Ok(SettingOffer::Offered)
    ));
    assert_eq!(
        rig.binding.hand_over(&authorization, &mut || true),
        Ok(DispatchResult::Taken(authorization.clone()))
    );
    let WorkReply::Dispatch(DispatchResult::SettingFinished {
        authorization: actual,
        observation,
    }) = result.await.unwrap()
    else {
        panic!("missing setting result")
    };
    assert_eq!(authorization, actual);
    observation
}

async fn finish_prompt(peer: &mut Peer, result: oneshot::Receiver<WorkReply>) {
    peer.send(completion()).await;
    assert!(matches!(
        result.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Confirmed(_),
            ..
        })
    ));
}

#[tokio::test]
async fn changing_model_replaces_efforts_and_refusals_preserve_the_next_turn() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let SettingObservation::AppliedWithReadback(initial) =
        change(&mut rig, 1, Kind::Effort, "high").await
    else {
        panic!("missing effort")
    };
    assert!(
        matches!(initial.catalogue.model_reasoning.for_model("fixture"),ModelReasoning::Select(levels) if levels.choices().len()==2)
    );
    assert!(matches!(
        initial.catalogue.model_reasoning.for_model("bare"),
        ModelReasoning::Unknown(ModelReasoningUnknown::Unavailable)
    ));
    let SettingObservation::AppliedWithReadback(switched) =
        change(&mut rig, 2, Kind::Model, "alternative").await
    else {
        panic!("missing model")
    };
    assert!(
        switched
            .catalogue
            .config_options
            .iter()
            .any(|o| o.category == Some(Kind::Effort)
                && o.current_value == ProviderConfigValue::Select("medium".into())
                && o.choices.len() == 1)
    );
    assert!(matches!(
        change(&mut rig, 3, Kind::Mode, "plan").await,
        SettingObservation::AppliedWithReadback(_)
    ));
    for (seq, kind, invalid, expected) in [
        (4, Kind::Model, "missing", Some("alternative")),
        (5, Kind::Effort, "high", Some("medium")),
        (6, Kind::Mode, "danger-full-access", Some("plan")),
        (7, Kind::Fast, "on", None),
    ] {
        let SettingObservation::Refused {
            current,
            catalogue: Some(catalogue),
        } = change(&mut rig, seq, kind, invalid).await
        else {
            panic!("invalid switch succeeded")
        };
        assert_eq!(current.map(|v| v.0), expected.map(str::to_owned));
        assert_eq!(catalogue.current_mode.as_deref(), Some("plan"));
    }
    let done = rig.offer(8, false);
    let params = peer.answer("turn/start", json!({"turn":active()})).await;
    assert_eq!(params["model"], "alternative");
    assert_eq!(params["approvalsReviewer"], "auto_review");
    assert_eq!(params["effort"], "medium");
    assert_eq!(params["collaborationMode"]["mode"], "plan");
    assert_eq!(
        params["collaborationMode"]["settings"]["model"],
        "alternative"
    );
    assert_eq!(
        params["collaborationMode"]["settings"]["reasoning_effort"],
        "medium"
    );
    finish_prompt(&mut peer, done).await;
    rig.finish().await;
}

#[tokio::test]
async fn refused_settings_cannot_allocate_a_thread() {
    let mut rig = Rig::new();
    for requested in [
        RequestedProviderSettings {
            mode: Some("never".into()),
            ..Default::default()
        },
        RequestedProviderSettings {
            fast: FastRequest::Explicit("on".into()),
            ..Default::default()
        },
    ] {
        assert!(matches!(
            rig.submit_open(create(requested)),
            Err(LifecycleRefusal::SettingValueNotOffered)
        ));
    }
    for requested in [
        RequestedProviderSettings {
            model: Some("absent".into()),
            ..Default::default()
        },
        RequestedProviderSettings {
            model: Some("alternative".into()),
            effort: Some("high".into()),
            ..Default::default()
        },
    ] {
        let opening = rig.submit_open(create(requested)).unwrap();
        let mut peer = rig.accept().await;
        tokio::select! {
            biased;
            result=opening=>assert!(matches!(result.unwrap(),OpeningFact::CreateFailed{remote:CreationEffect::None,failure:OpeningFailure::Refused(ProviderWireFailure{kind:ProviderWireFailureKind::InvalidParams,code:-32602,..}),..})),
            request=peer.receive()=>panic!("unexpected create {request}"),
        }
    }
    assert_eq!(rig.claim_counts(), (0, 2));
    rig.finish().await;
}

async fn restore_selection(
    rig: &Rig,
    run: RunAttempt<LoadAttempt>,
    kind: Kind,
    selection: RestoredSetting,
    catalogue: std::sync::Arc<ProviderSettingsCatalogRecord>,
) -> (
    RestoreSettingOutcome,
    std::sync::Arc<ProviderSettingsCatalogRecord>,
) {
    let RestoredSetting::Reapply { application, value } = selection else {
        panic!("Codex settings are scoped to the thread")
    };
    let setting = OwnerSetting {
        kind,
        change: RunAttempt {
            generation: run.generation,
            attempt: application,
        },
    };
    let (reply, rx) = receipt();
    let mut reserved = Some(reply);
    rig.binding
        .put_setting_back(
            SettingAttempt {
                restore: run,
                setting,
                value,
                catalogue,
            },
            &mut || ReplyAdmission::Reserved(reserved.take().unwrap()),
        )
        .unwrap();
    let SettingFact::Setting {
        restore,
        setting: actual,
        outcome,
        catalogue: Some(catalogue),
    } = rx.await.unwrap()
    else {
        panic!("missing setting result")
    };
    assert_eq!(run, restore);
    assert_eq!(setting, actual);
    (outcome, catalogue)
}

#[tokio::test]
async fn restore_uses_saved_model_and_effort_and_reapplies_only_offered_modes() {
    let mut rig = Rig::new();
    let run = RunAttempt {
        generation: generation(),
        attempt: LoadAttempt(id(4)),
    };
    let opening = rig
        .submit_open(OpenRequest::Restore {
            recreate_if_empty: false,
            owner: owner(),
            run,
            session: HarnessSessionId(thread()),
            via: RestoreVia::Load,
            setup: setup(),
            requested_mode: Some("default".into()),
            requested_model: Some("fixture".into()),
            requested_effort: Some("high".into()),
        })
        .unwrap();
    let mut peer = rig.accept_socket().await;
    let mut first = models();
    let second = first["data"].as_array_mut().unwrap().split_off(1);
    first["nextCursor"] = json!("next");
    peer.answer("model/list", first).await;
    let next = peer
        .answer("model/list", json!({"data":second,"nextCursor":null}))
        .await;
    assert_eq!(next["cursor"], "next");
    peer.answer("collaborationMode/list",json!({"data":[{"mode":"default","name":"Default"},{"mode":"plan","name":"Plan"},{"mode":"plan","name":"Plan again"},{"mode":"never","name":"Unsafe"},{"mode":null,"name":"Unknown"}]})).await;
    let resume = peer
        .answer(
            "thread/resume",
            json!({"thread":{"id":thread()},"model":"fixture","reasoningEffort":"low"}),
        )
        .await;
    assert_eq!(resume["model"], "fixture");
    peer.history(vec![], vec![]).await;
    let OpeningFact::Restored {
        opening: RestoredOpening::Loaded { readback, .. },
        ..
    } = opening.await.unwrap()
    else {
        panic!("not restored")
    };
    assert_eq!(readback.catalogue.modes.len(), 2);
    assert_eq!(
        readback
            .catalogue
            .config_options
            .first()
            .unwrap()
            .choices
            .len(),
        3
    );
    let (outcome, catalogue) = restore_selection(
        &rig,
        run,
        Kind::Effort,
        readback.effort.unwrap(),
        readback.catalogue,
    )
    .await;
    assert_eq!(
        outcome,
        RestoreSettingOutcome::Confirmed(SettingValueId("high".into()))
    );
    let setting = OwnerSetting {
        kind: Kind::Mode,
        change: RunAttempt {
            generation: generation(),
            attempt: SettingApplication(id(42)),
        },
    };
    let (reply, rx) = receipt();
    let mut reserved = Some(reply);
    rig.binding
        .put_setting_back(
            SettingAttempt {
                restore: run,
                setting,
                value: SettingValueId("plan".into()),
                catalogue,
            },
            &mut || ReplyAdmission::Reserved(reserved.take().unwrap()),
        )
        .unwrap();
    let SettingFact::Mode {
        outcome: RestoreModeOutcome::Confirmed(value),
        catalogue: Some(catalogue),
        ..
    } = rx.await.unwrap()
    else {
        panic!("mode not confirmed")
    };
    assert_eq!(value.0, "plan");
    let report = rig
        .binding
        .accept_settings(
            OpenAttempt::Restore(run),
            &AcceptedRunSettings {
                catalogue,
                router_auto_requested: false,
            },
            &[],
        )
        .unwrap();
    assert_eq!(report.settings.mode.as_deref(), Some("plan"));
    assert_eq!(report.settings.effort.as_deref(), Some("high"));
    assert_eq!(report.settings.model.as_deref(), Some("fixture"));
    assert_eq!(report.observed.len(), 3);
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    let done = rig.offer(1, false);
    let params = peer.answer("turn/start", json!({"turn":active()})).await;
    assert_eq!(
        params["collaborationMode"]["settings"]["reasoning_effort"],
        "high"
    );
    finish_prompt(&mut peer, done).await;
    rig.finish().await;
}

#[tokio::test]
async fn retired_model_and_mode_are_not_sent_or_substituted_for_thread_readback() {
    let mut rig = Rig::new();
    let run = RunAttempt {
        generation: generation(),
        attempt: LoadAttempt(id(4)),
    };
    let opening = rig
        .submit_open(OpenRequest::Restore {
            recreate_if_empty: false,
            owner: owner(),
            run,
            session: HarnessSessionId(thread()),
            via: RestoreVia::Load,
            setup: setup(),
            requested_mode: Some("retired-mode".into()),
            requested_model: Some("retired-model".into()),
            requested_effort: Some("high".into()),
        })
        .unwrap();
    let mut peer = rig.accept().await;
    let resume = peer.answer("thread/resume",json!({"thread":{"id":thread()},"model":"fixture","reasoningEffort":"low","collaborationMode":{"mode":"default"}})).await;
    assert!(resume.get("model").is_none());
    peer.history(vec![], vec![]).await;
    let OpeningFact::Restored {
        opening: RestoredOpening::Loaded { readback, .. },
        ..
    } = opening.await.unwrap()
    else {
        panic!("retired model prevented restore")
    };
    assert_eq!(
        readback.mode,
        RestoredMode::NotOffered {
            current: Some(SettingValueId("default".into()))
        }
    );
    let model = readback.model.unwrap();
    assert!(matches!(&model, RestoredSetting::Reapply{value,..} if value.0=="retired-model"));
    let (outcome, catalogue) =
        restore_selection(&rig, run, Kind::Model, model, readback.catalogue).await;
    assert!(matches!(outcome, RestoreSettingOutcome::Rejected { .. }));
    let effective = provider_session_machines::ProviderSettingsCatalog::from_record(catalogue)
        .effective_settings();
    assert_eq!(effective.model.as_deref(), Some("fixture"));
    assert_eq!(effective.effort.as_deref(), Some("low"));
    rig.activate(&mut peer, ActivationSetup::Restored(run))
        .await;
    let done = rig.offer(1, false);
    let params = peer.answer("turn/start", json!({"turn":active()})).await;
    assert_eq!(params["model"], "fixture");
    assert_eq!(params["effort"], "low");
    assert_eq!(params["collaborationMode"]["mode"], "default");
    finish_prompt(&mut peer, done).await;
    rig.finish().await;
}

#[tokio::test]
async fn effort_without_saved_model_uses_the_resumed_model_in_both_directions() {
    for (effort, offered) in [("medium", true), ("high", false)] {
        let mut rig = Rig::new();
        let run = RunAttempt {
            generation: generation(),
            attempt: LoadAttempt(id(4)),
        };
        let opening = rig
            .submit_open(OpenRequest::Restore {
                recreate_if_empty: false,
                owner: owner(),
                run,
                session: HarnessSessionId(thread()),
                via: RestoreVia::Resume,
                setup: setup(),
                requested_mode: None,
                requested_model: None,
                requested_effort: Some(effort.into()),
            })
            .unwrap();
        let mut peer = rig.accept().await;
        let params = peer
            .answer(
                "thread/resume",
                json!({"thread":{"id":thread()},"model":"alternative","reasoningEffort":"medium"}),
            )
            .await;
        assert!(params.get("model").is_none());
        peer.history(vec![], vec![]).await;
        let OpeningFact::Restored {
            opening: RestoredOpening::Resumed { readback, .. },
            ..
        } = opening.await.unwrap()
        else {
            panic!("saved effort prevented restore")
        };
        assert!(readback.model.is_none());
        let (outcome, catalogue) = restore_selection(
            &rig,
            run,
            Kind::Effort,
            readback.effort.unwrap(),
            readback.catalogue,
        )
        .await;
        if offered {
            assert_eq!(
                outcome,
                RestoreSettingOutcome::Confirmed(SettingValueId("medium".into()))
            );
        } else {
            assert!(matches!(outcome, RestoreSettingOutcome::Rejected { .. }));
        }
        let settings = provider_session_machines::ProviderSettingsCatalog::from_record(catalogue);
        assert_eq!(settings.advertised_values(Kind::Effort), ["medium"]);
        rig.activate(&mut peer, ActivationSetup::Restored(run))
            .await;
        let done = rig.offer(1, false);
        let params = peer.answer("turn/start", json!({"turn":active()})).await;
        assert_eq!(params["model"], "alternative");
        assert_eq!(params["effort"], "medium");
        finish_prompt(&mut peer, done).await;
        rig.finish().await;
    }
}

#[tokio::test]
async fn changed_skills_replace_paths_and_a_discovery_failure_does_not_end_the_turn() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    assert!(
        matches!(rig.skills.recv().await,Some(LifecycleFact::SkillView{view,..}) if matches!(&view.skills,SkillView::Available{skills,..} if skills.is_empty()))
    );
    peer.send(json!({"method":"skills/changed","params":{}}))
        .await;
    let args=peer.answer("skills/list",json!({"data":[{"cwd":"/fixture","errors":[],"skills":[{"name":"explain","path":"/fixture/SKILL.md","enabled":true,"scope":"repo","description":"Explain"}]}]})).await;
    assert_eq!(args["forceReload"], true);
    assert!(
        matches!(rig.skills.recv().await,Some(LifecycleFact::SkillView{view,..}) if matches!(&view.skills,SkillView::Available{skills,..} if skills.len()==1))
    );
    let authorization = auth(1, AuthorizationTarget::NewTurn);
    let (reply, done) = receipt();
    rig.binding.set_scope(TurnMembership::Provisional {
        run: generation(),
        turn: turn(),
    });
    rig.binding
        .offer_prompt(
            authorization.clone(),
            turn(),
            HarnessContent::Input(&[PromptContent::text("$explain $explain".into()).unwrap()]),
            reply,
        )
        .unwrap();
    assert_eq!(
        rig.binding.hand_over(&authorization, &mut || true),
        Ok(DispatchResult::Taken(authorization))
    );
    let params = peer.answer("turn/start", json!({"turn":active()})).await;
    assert_eq!(params["input"].as_array().unwrap().len(), 2);
    assert_eq!(
        params["input"][1],
        json!({"type":"skill","name":"explain","path":"/fixture/SKILL.md"})
    );
    peer.send(json!({"method":"skills/changed","params":{}}))
        .await;
    let discover = peer.read("skills/list").await;
    peer.send(json!({"id":discover["id"],"error":{"code":-32603,"message":"not available"}}))
        .await;
    assert!(
        matches!(rig.skills.recv().await,Some(LifecycleFact::SkillView{view,..}) if matches!(&view.skills,SkillView::Unavailable(SkillSourceError::ProviderUnavailable)))
    );
    finish_prompt(&mut peer, done).await;
    rig.finish().await;
}

// Codex keeps its previous collaboration mode when the field is omitted.
#[tokio::test]
async fn switching_back_from_plan_sends_an_explicit_default_mode() {
    let mut rig = Rig::new();
    let mut peer = rig.create().await;
    let run = TransportRun {
        incarnation: owner().incarnation,
        generation: generation(),
    };
    for (seq, mode) in [(1, "plan"), (3, "default")] {
        assert!(matches!(
            change(&mut rig, seq, Kind::Mode, mode).await,
            SettingObservation::AppliedWithReadback(_)
        ));
        let turn = TurnId(id(50 + seq));
        rig.binding.set_scope(TurnMembership::Provisional {
            run: run.generation,
            turn,
        });
        let lease = rig
            .binding
            .install_approval_lease_before_offer(ExactTurn { run, turn }, ())
            .unwrap();
        let auth = auth(seq + 1, AuthorizationTarget::NewTurn);
        let (reply, finished) = receipt();
        let blocks = [PromptContent::text("mode check".into()).unwrap()];
        rig.binding
            .offer_prompt(auth.clone(), turn, HarnessContent::Input(&blocks), reply)
            .unwrap();
        assert_eq!(
            rig.binding.hand_over(&auth, &mut || true),
            Ok(DispatchResult::Taken(auth))
        );
        let native = id(60 + seq).to_string();
        let params = peer
            .answer(
                "turn/start",
                json!({"turn":{"id":native,"status":"inProgress","items":[]}}),
            )
            .await;
        assert_eq!(params["collaborationMode"]["mode"], mode);
        peer.send(json!({"method":"turn/completed","params":{"threadId":thread(),"turn":{"id":native,"status":"completed","items":[]}}})).await;
        assert!(matches!(
            finished.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::PromptFinished {
                outcome: WireOutcome::Confirmed(_),
                ..
            })
        ));
        drop(lease);
        rig.binding.set_scope(TurnMembership::End {
            run: run.generation,
            turn,
        });
    }
    rig.finish().await;
}
