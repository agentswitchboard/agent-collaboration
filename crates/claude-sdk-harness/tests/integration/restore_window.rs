use super::*;
use claude_sdk_harness::session_controls::Controls;
use provider_session_machines::ProviderSettingsCatalog;
use tokio::sync::Notify;

fn restore_setup() -> OpenSetup {
    OpenSetup {
        cwd: "/work".into(),
        work_roots: Default::default(),
        scratch_folder: None,
        mcp_session_auth: None,
    }
}

#[tokio::test]
async fn reset_reports_the_inner_transcript_once_and_keeps_the_live_bridge_handle() {
    for (cwd, prompt) in [
        ("/work", "reset transcript"),
        ("/reset-at-open", "continue"),
    ] {
        let mut fixture = Fixture::new();
        fixture.activate_at(cwd).await;
        let (reply, lease) = fixture.prompt(prompt);
        assert!(matches!(
            reply.await.unwrap(),
            WorkReply::Dispatch(DispatchResult::PromptFinished {
                outcome: WireOutcome::Confirmed(_),
                ..
            })
        ));
        drop(lease);

        let mut resets = Vec::new();
        while let Ok(fact) = fixture.facts.try_recv() {
            if let SessionLifecycleFact::ConversationReset {
                run,
                new_provider_session_id,
            } = fact
            {
                assert_eq!(run, fixture.run.generation);
                resets.push(new_provider_session_id.0.clone());
                fixture
                    .binding
                    .note_provider_session_reset(run, new_provider_session_id);
            }
        }
        assert_eq!(resets, ["01900000-0000-7000-8000-000000000099"], "{cwd}");
        // The bridge only knows the original handle. Retargeting it would return not_open.
        let (reply, closed) = channel();
        fixture
            .binding
            .close(
                RunAttempt {
                    generation: fixture.run.generation,
                    attempt: CloseAttempt(Uuid::now_v7()),
                },
                reply,
            )
            .unwrap();
        assert!(matches!(closed.await.unwrap(), CloseFact::Closed { .. }));
        fixture.stop().await;
    }
}

async fn sdk_directories(setup: OpenSetup, restore: Option<RestoreVia>) -> Vec<String> {
    let mut fixture = Fixture::new();
    let request = match restore {
        None => OpenRequest::Create {
            owner: fixture.owner,
            attempt: CreateAttempt(Uuid::now_v7()),
            registration: CreateRegistration::Standalone,
            setup,
            requested: RequestedProviderSettings::default(),
        },
        Some(via) => OpenRequest::Restore {
            owner: fixture.owner,
            run: fixture.run,
            session: HarnessSessionId(id()),
            via,
            setup,
            requested_mode: None,
            requested_model: None,
            requested_effort: None,
        },
    };
    let (reply, response) = channel();
    fixture
        .binding
        .open(request, reply, fixture.events.clone(), live())
        .unwrap();
    let (attempt, activation, accepted) = match response.await.unwrap() {
        OpeningFact::Created { attempt, .. } => {
            let (reply, result) = channel();
            fixture
                .binding
                .configure_created(attempt, reply, live())
                .unwrap();
            let CreatedSetupFact::Configured { report, .. } = result.await.unwrap() else {
                panic!("failed to configure created session")
            };
            (
                OpenAttempt::Create(attempt),
                ActivationSetup::Created {
                    attempt,
                    generation: fixture.run.generation,
                },
                AcceptedRunSettings {
                    catalogue: report.catalogue,
                    router_auto_requested: report.router_auto_requested,
                },
            )
        }
        OpeningFact::Restored { run, opening } => {
            let readback = match opening {
                RestoredOpening::Loaded { readback, .. }
                | RestoredOpening::Resumed { readback, .. } => readback,
            };
            (
                OpenAttempt::Restore(run),
                ActivationSetup::Restored(run),
                AcceptedRunSettings {
                    catalogue: readback.catalogue,
                    router_auto_requested: readback.router_auto_requested,
                },
            )
        }
        _ => panic!("failed to open session"),
    };
    fixture.binding.accept_settings(attempt, &accepted).unwrap();
    fixture
        .binding
        .activate(activation, accepted, fixture.events.clone(), live())
        .unwrap();
    let (reply, _lease) = fixture.prompt("echo directories");
    let WorkReply::Dispatch(DispatchResult::PromptFinished {
        outcome: WireOutcome::Confirmed(done),
        ..
    }) = reply.await.unwrap()
    else {
        panic!("SDK did not report the session directories")
    };
    fixture.stop().await;
    serde_json::from_str(&done.response).unwrap()
}

#[tokio::test]
async fn sdk_directories_put_scratch_first_once_on_create_load_and_resume() {
    let mut setup = restore_setup();
    setup.scratch_folder = Some("/scratch".into());
    setup.work_roots.roots = ["/root-a", "/scratch", "/root-b"].map(Into::into).into();
    for restore in [None, Some(RestoreVia::Load), Some(RestoreVia::Resume)] {
        assert_eq!(
            sdk_directories(setup.clone(), restore).await,
            ["/scratch", "/root-a", "/root-b"],
            "{restore:?}"
        );
    }
}

#[tokio::test]
async fn sdk_directories_keep_first_occurrence_order_without_scratch() {
    let mut setup = restore_setup();
    setup.work_roots.roots = ["/root-b", "/root-a", "/root-b"].map(Into::into).into();
    for restore in [None, Some(RestoreVia::Load), Some(RestoreVia::Resume)] {
        assert_eq!(
            sdk_directories(setup.clone(), restore).await,
            ["/root-b", "/root-a"],
            "{restore:?}"
        );
    }
}

#[tokio::test]
async fn sdk_directories_include_scratch_even_without_work_roots() {
    let mut setup = restore_setup();
    setup.scratch_folder = Some("/scratch".into());
    assert_eq!(sdk_directories(setup, None).await, ["/scratch"]);
}

async fn assert_auto_restore(session: HarnessSessionId, via: RestoreVia) {
    let mut fixture = Fixture::new();
    let (reply, response) = channel();
    let request = OpenRequest::Restore {
        owner: fixture.owner,
        run: fixture.run,
        session,
        via,
        setup: restore_setup(),
        requested_mode: None,
        requested_model: None,
        requested_effort: None,
    };
    fixture
        .binding
        .open(request, reply, fixture.events.clone(), live())
        .unwrap();
    let OpeningFact::Restored { run, opening } = response.await.unwrap() else {
        panic!("{via:?} failed without a recorded mode")
    };
    assert_eq!(run, fixture.run);
    let readback = match (via, opening) {
        (RestoreVia::Load, RestoredOpening::Loaded { readback, .. })
        | (RestoreVia::Resume, RestoredOpening::Resumed { readback, .. }) => readback,
        _ => panic!("unexpected restore path for {via:?}"),
    };
    fixture.stop().await;
    let observed = ProviderSettingsCatalog::from_record(readback.catalogue).effective_settings();
    assert_eq!(observed.mode.as_deref(), Some("auto"), "{via:?}");
    assert!(readback.router_auto_requested, "{via:?}");
}

#[tokio::test]
async fn saved_session_without_a_mode_loads_in_auto() {
    assert_auto_restore(HarnessSessionId(id()), RestoreVia::Load).await;
}

#[tokio::test]
async fn saved_session_without_a_mode_resumes_in_auto() {
    assert_auto_restore(HarnessSessionId(id()), RestoreVia::Resume).await;
}

#[tokio::test]
async fn fork_without_a_recorded_mode_loads_in_auto() {
    let controls = Controls {
        launch: launch(),
        clock: clock(),
    };
    let parent = HarnessSessionId(id());
    let reply = controls
        .fork(ForkOpening {
            parent: parent.clone(),
            setup: restore_setup(),
            mode: "auto".into(),
            cut_message_id: None,
        })
        .await;
    let ForkReply::Created(child) = reply else {
        panic!("fork was not created")
    };
    assert_ne!(child, parent);
    assert_auto_restore(child, RestoreVia::Load).await;
}

struct ReplayGate {
    entered: Notify,
    release: Notify,
}
impl EventPort<SessionLifecycleFact> for ReplayGate {
    fn send<'a>(&'a self, event: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async move {
            let SessionLifecycleFact::Replay { history, .. } = event else {
                panic!("live event entered replay")
            };
            assert!(history.iter().any(|item|matches!(item,SessionObservation::Event(session_event_model::SessionEvent::ItemStarted{item}) if item.text.as_deref()==Some("history"))));
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn restored_settings_are_confirmed_only_after_ingress_accepts_the_entire_replay() {
    let mut fixture = Fixture::new();
    let gate = Arc::new(ReplayGate {
        entered: Notify::new(),
        release: Notify::new(),
    });
    let (reply, mut response) = channel();
    let request = OpenRequest::Restore {
        owner: fixture.owner,
        run: fixture.run,
        session: HarnessSessionId(id()),
        via: RestoreVia::Load,
        setup: OpenSetup {
            cwd: "/unsafe".into(),
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        requested_mode: Some("default".into()),
        requested_model: Some("sonnet".into()),
        requested_effort: Some("low".into()),
    };
    fixture
        .binding
        .open(request, reply, gate.clone(), live())
        .unwrap();
    tokio::select! {
        ()=gate.entered.notified()=>{},
        _=&mut response=>panic!("restore finished before replay"),
    }
    assert!(matches!(
        response.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    assert!(fixture.facts.try_recv().is_err());
    gate.release.notify_one();
    let OpeningFact::Restored {
        run,
        opening: RestoredOpening::Loaded { readback, .. },
    } = response.await.unwrap()
    else {
        panic!("restore failed")
    };
    let observed =
        ProviderSettingsCatalog::from_record(readback.catalogue.clone()).effective_settings();
    assert_eq!(observed.mode.as_deref(), Some("default"));
    assert_eq!(observed.model.as_deref(), Some("sonnet"));
    assert_eq!(observed.effort.as_deref(), Some("low"));
    assert_eq!(run, fixture.run);
    let accepted = AcceptedRunSettings {
        catalogue: readback.catalogue,
        router_auto_requested: false,
    };
    fixture
        .binding
        .accept_settings(OpenAttempt::Restore(run), &accepted)
        .unwrap();
    assert!(fixture.facts.try_recv().is_err());
    fixture
        .binding
        .activate(
            ActivationSetup::Restored(run),
            accepted,
            fixture.events.clone(),
            live(),
        )
        .unwrap();
    assert!(
        matches!(fixture.facts.recv().await,Some(SessionLifecycleFact::SkillView{run:g,..}) if g==run.generation)
    );
    fixture.stop().await;
}

#[tokio::test]
async fn retiring_a_session_settles_the_in_flight_prompt_without_claiming_no_effect() {
    let mut fixture = Fixture::new();
    fixture.activate().await;
    let (reply, _lease) = fixture.prompt("hold");
    loop {
        if let SessionLifecycleFact::StreamFlush { .. } = fixture.facts.recv().await.unwrap() {
            break;
        }
    }

    fixture.stop().await;

    let WorkReply::Dispatch(DispatchResult::PromptFailed { failure, .. }) = reply.await.unwrap()
    else {
        panic!("retired prompt lost its settlement")
    };
    assert!(!failure.definitely_no_effect());
}

#[tokio::test]
async fn sdk_idle_releases_running_activity_and_keeps_orphaned_delivery_unknown() {
    let mut fixture = Fixture::new();
    fixture.activate().await;
    let (reply, _lease) = fixture.prompt("orphan");
    let mut activity = vec![];
    loop {
        if let SessionLifecycleFact::ObservedActivity {
            run,
            activity: value,
        } = fixture.facts.recv().await.unwrap()
        {
            assert_eq!(run, fixture.run.generation);
            activity.push(value);
            if value == ObservedRunActivity::Idle {
                break;
            }
        }
    }
    assert_eq!(
        activity,
        [
            ObservedRunActivity::Running,
            ObservedRunActivity::Running,
            ObservedRunActivity::Idle
        ]
    );
    assert!(matches!(
        reply.await.unwrap(),
        WorkReply::Dispatch(DispatchResult::PromptFinished {
            outcome: WireOutcome::Unknown,
            ..
        })
    ));
    fixture.stop().await;
}
