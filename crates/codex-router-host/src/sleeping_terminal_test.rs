//! Exercise production admission and both stores with controlled pane observations.
use super::*;
use crate::push_delivery_test_support::{PeerRegistry, RecordingPeerWriter};
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody, test_support::DeterministicTestKeychainAccess,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_credentials_store::{EnrollmentRowChange, EnrollmentRowWrite, StoredEnrollmentRow};
use switchboard_message_system::{CentralWorkPort, EnrollmentPair};
use switchboard_rex_delivery::{
    LiveTerminalPresence as Presence,
    binding_registry::RexChatState,
    domain::{OpenChat, RexNudgeOutcome, RexUnavailableReason as Failure},
    ports::RexSessionKind,
};
use switchboard_session_registration::InteractiveSessionCredentials;

type Sessions = Arc<OnceLock<InteractiveSessionCredentials>>;

async fn database(recipient: &Recipient) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(recipient.rig.root.path().join("credentials.sqlite")),
    )
    .await
    .unwrap()
}

async fn enroll(recipient: &Recipient) -> Sessions {
    let mut db = database(recipient).await;
    let now = recipient.rig.clock.utc_now().timestamp_millis();
    sqlx::query("INSERT INTO machine_identity(machine_id,created_at,updated_at) VALUES(?,?,?)")
        .bind(MACHINE)
        .bind(now)
        .bind(now)
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let credentials = recipient.loader.credentials.get().unwrap().clone();
    let machine = MACHINE.parse().unwrap();
    let applied = credentials
        .lock()
        .await
        .write_enrollment_row(&machine, 0, now, |_| {
            EnrollmentRowChange::<()>::Write(StoredEnrollmentRow::Active {
                generation: 1,
                organization_id: ORG.into(),
                deployment: "https://central.example/".into(),
                enrollment_id: ENROLLMENT.into(),
                owner_person_id: None,
                sealed: vec![1; 30],
            })
        })
        .await
        .unwrap();
    assert_eq!(applied, EnrollmentRowWrite::Applied);
    let pair = EnrollmentPair::new(
        ORG.parse().unwrap(),
        "https://central.example/".parse().unwrap(),
    )
    .unwrap();
    let calls = CentralWorkPort::for_registered_test_lane(Default::default(), pair, machine);
    Arc::new(OnceLock::from(InteractiveSessionCredentials::new(
        calls,
        KeychainDataKeyCustody::with_keychain(
            recipient.rig.root.path().join("secrets"),
            Arc::new(DeterministicTestKeychainAccess),
        ),
        credentials,
        Some(recipient.rig.store.clone()),
        recipient.rig.clock.clone(),
    )))
}

fn compose(
    recipient: &mut Recipient,
    fake: &Arc<FakeRex>,
    sessions: &Sessions,
) -> RexBindingRegistrar {
    let clock = recipient.rig.clock.clone();
    let peers = PeerRegistry::empty();
    let mut binding = crate::rex_composition::compose_rex(
        recipient.rig.root.path(),
        Some(&MACHINE.parse().unwrap()),
        Arc::downgrade(sessions),
        recipient.loader.credentials.get().unwrap(),
        peers
            .terminals(RecordingPeerWriter::written(), clock.clone())
            .registry,
        clock,
        tokio_util::sync::CancellationToken::new(),
    )
    .unwrap()
    .unwrap();
    assert!(!binding.registrar.services.nudge_enabled && binding.fallback.is_none());
    let services = &mut binding.registrar.services;
    services.delivery = fake.clone();
    services.process = fake.clone();
    services.open_chat = fake.clone();
    install_terminal(recipient, services.clone());
    binding.registrar
}

async fn deferred(recipient: &Recipient) {
    assert!(matches!(
        recipient
            .notice()
            .ready(&mail_target_for(MACHINE, SESSION))
            .await,
        Err(NoticeDeferred::WaitingForSession)
    ));
    assert_eq!(
        recipient.wake(MessageDelivery::Auto).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Deferred))
    );
}

#[tokio::test]
async fn managed_pane_blocks_sleeping_delivery_across_restart_without_enabling_nudges() {
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let harness = request.harness;
    let sessions = enroll(&recipient).await;
    let registrar = compose(&mut recipient, &fake, &sessions);
    let lookup = &registrar.services.admission;
    assert_eq!(
        lookup.session_kind(&target, harness).await.unwrap(),
        RexSessionKind::Managed
    );
    assert!(
        !lookup
            .is_admitted_interactive_session(&target, harness)
            .await
            .unwrap()
    );
    assert_eq!(registrar.bind(request).await, Err(Failure::NotAdmitted));
    assert!(registrar.services.registry.get(&target).is_none());
    let restarted = compose(&mut recipient, &fake, &sessions);
    for service in [&registrar.services, &restarted.services] {
        assert_eq!(service.live_terminal_status(&target).await, Presence::Live);
        assert!(service.registry.get(&target).is_none());
        assert!(
            matches!(service.registry.report().as_slice(), [(saved, chat)]
            if saved == &target && matches!(chat.state,RexChatState::NotBound(RexNudgeOutcome::Unavailable(Failure::NotAdmitted))))
        );
        install_terminal(&mut recipient, service.clone());
        assert!(matches!(
            recipient.notice().ready(&target).await,
            Err(NoticeDeferred::NotOpen)
        ));
        assert_eq!(
            recipient.wake(MessageDelivery::Auto).await,
            WakeTierOutcome::NotMine
        );
    }
    assert!(fake.state().sent.is_empty());
    recipient.finish(&[]).await;
}

#[tokio::test]
async fn inherited_pane_environment_never_establishes_presence() {
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let sessions = enroll(&recipient).await;
    let registrar = compose(&mut recipient, &fake, &sessions);
    fake.state().router_pid = Some(40);
    assert_eq!(registrar.bind(request).await, Err(Failure::ChatNotInPane));
    assert_eq!(
        registrar.services.live_terminal_status(&target).await,
        Presence::Absent
    );
    assert!(fake.state().saved.is_empty());
    assert!(
        fake.state()
            .calls
            .iter()
            .all(|call| matches!(*call, "status" | "inspect" | "process"))
    );
    assert!(!registrar.services.registry.is_presence_unknown(&target));
    recipient.finish(&[]).await;
}

#[tokio::test]
async fn lasting_rex_failure_releases_sleeping_delivery_when_the_announcing_program_exits() {
    for (source, reason) in [
        ("api", Failure::RexTooOld),
        ("binary", Failure::RexBinaryMissing),
        ("permissions", Failure::InvalidSocketPermissions),
        ("unreachable", Failure::ServerUnreachable),
        ("inspect", Failure::Timeout),
    ] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        fake.state().failure = Some(source);
        assert_eq!(registrar.bind(request).await, Err(reason));
        let services = &registrar.services;
        assert_eq!(
            services.live_terminal_status(&target).await,
            Presence::Unknown
        );
        assert!(services.registry.get(&target).is_none());
        deferred(&recipient).await;
        assert!(!recipient.rig.root.path().join("wire.jsonl").exists());

        fake.state().started = None;
        assert_eq!(
            services.live_terminal_status(&target).await,
            Presence::Absent,
            "{source}"
        );
        assert!(!services.registry.is_presence_unknown(&target));
        assert!(matches!(
            recipient.wake(MessageDelivery::Auto).await,
            WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
        ));
        assert_eq!(fake.state().failure, Some(source));
        recipient.finish(&["session/load", "session/prompt"]).await;
    }
}

#[tokio::test]
async fn an_unreachable_pane_stops_blocking_explicit_load_after_pid_reuse() {
    use crate::provider_acp_session_loading::{
        ProviderSessionLoadOutcome, ensure_provider_session_loaded,
    };
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let sessions = enroll(&recipient).await;
    let registrar = compose(&mut recipient, &fake, &sessions);
    fake.state().failure = Some("api");
    assert_eq!(registrar.bind(request).await, Err(Failure::RexTooOld));
    let load = || {
        ensure_provider_session_loaded(
            &recipient.rig.supervisor,
            &recipient.rig.store,
            recipient.loader.ownership.as_ref(),
            &recipient.rig.target,
            collaboration_contracts::LoadPolicy::MayLoad,
        )
    };
    assert!(matches!(
        load().await,
        ProviderSessionLoadOutcome::Unavailable { .. }
    ));
    assert!(!recipient.rig.root.path().join("wire.jsonl").exists());
    fake.state().started = Some(99_999);
    assert_eq!(
        registrar.services.live_terminal_status(&target).await,
        Presence::Absent
    );
    assert!(!registrar.services.registry.is_presence_unknown(&target));
    assert_eq!(load().await, ProviderSessionLoadOutcome::Ready);
    recipient.finish(&["session/load"]).await;
}

#[tokio::test]
async fn a_shell_or_a_harness_beyond_the_router_cannot_leave_a_claim() {
    for (name, router) in [("zsh", None), ("agy", Some(50))] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        fake.state().name = name.into();
        fake.state().router_pid = router;
        fake.state().ancestors = Some(vec![41, 50, 40]);
        fake.state().failure = Some("api");
        assert_eq!(registrar.bind(request).await, Err(Failure::RexTooOld));
        assert!(!registrar.services.registry.is_presence_unknown(&target));
        assert_eq!(
            registrar.services.live_terminal_status(&target).await,
            Presence::Absent
        );
        recipient.finish(&[]).await;
    }
}

#[tokio::test]
async fn process_inspection_retries_independently_of_an_outdated_rex() {
    for recover_while_running in [false, true] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        fake.state().router_pid = Some(50);
        fake.state().ancestors = Some(vec![41, 40, 50]);
        fake.state().failure = Some("api");
        fake.state().inspection_unavailable = true;
        assert_eq!(registrar.bind(request).await, Err(Failure::RexTooOld));
        let services = &registrar.services;
        assert_eq!(
            services.live_terminal_status(&target).await,
            Presence::Unknown
        );
        fake.state().inspection_unavailable = false;
        if recover_while_running {
            assert_eq!(
                services.live_terminal_status(&target).await,
                Presence::Unknown
            );
            // A second failed listing must not lose the recovered start time.
            fake.state().inspection_unavailable = true;
        }
        fake.state().started = None;
        assert_eq!(
            services.live_terminal_status(&target).await,
            Presence::Absent
        );
        assert!(!services.registry.is_presence_unknown(&target));
        recipient.finish(&[]).await;
    }
}

#[tokio::test]
async fn transient_pane_checks_defer_both_visits_without_a_load() {
    for (source, reason) in [
        ("reply", Failure::ProtocolError("reply")),
        ("api", Failure::RexTooOld),
        ("permissions", Failure::InvalidSocketPermissions),
        ("binary", Failure::RexBinaryMissing),
        ("ancestry", Failure::ProcessUnknown),
        ("unreachable", Failure::ServerUnreachable),
        ("inspect", Failure::Timeout),
        ("ps", Failure::ProcessUnknown),
        ("open", Failure::OpenChatUnknown),
        ("admission", Failure::AdmissionUnknown),
    ] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        if source == "admission" {
            drop(sessions);
        }
        if source == "open" {
            fake.state().open_chat = OpenChat::NoAnswer;
        }
        fake.state().failure = Some(source);
        assert_eq!(registrar.bind(request).await, Err(reason));
        assert_eq!(
            registrar.services.live_terminal_status(&target).await,
            Presence::Unknown
        );
        deferred(&recipient).await;
        recipient.finish(&[]).await;
    }
}

#[tokio::test]
async fn damaged_saved_pane_preserves_healthy_presence_and_blocks_unproved_loads() {
    for invalid_block in [false, true] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        assert_eq!(registrar.bind(request).await, Err(Failure::NotAdmitted));
        let healthy = save_other_pane(&recipient).await;
        let store = recipient.loader.credentials.get().unwrap().clone();
        let mut db = database(&recipient).await;
        let damaged = if invalid_block {
            sqlx::query(
                "UPDATE rex_pane_bindings SET rex_block_id='invalid' WHERE agent_session_id=?",
            )
        } else {
            sqlx::query("UPDATE rex_pane_bindings SET program_pid=-1 WHERE agent_session_id=?")
        }
        .bind(SESSION)
        .execute(&mut db)
        .await
        .unwrap();
        assert_eq!(damaged.rows_affected(), 1);
        let services = compose(&mut recipient, &fake, &sessions).services;
        assert_eq!(
            services.live_terminal_status(&healthy).await,
            Presence::Live
        );
        assert_eq!(services.registry.has_unreadable_panes(), !invalid_block);
        assert_eq!(
            services.registry.is_saved_pane_unreadable(&target),
            invalid_block
        );
        let unrelated = mail_target_for(MACHINE, "unrelated");
        assert_eq!(
            services.live_terminal_status(&unrelated).await,
            if invalid_block {
                Presence::Absent
            } else {
                Presence::Unknown
            }
        );
        assert_eq!(
            services.live_terminal_status(&target).await,
            Presence::Unknown
        );
        deferred(&recipient).await;
        let rows = store.lock().await.rex_panes().await.unwrap();
        assert_eq!(rows.unreadable, usize::from(!invalid_block));
        assert_eq!(rows.panes.len() + rows.unreadable, 2);
        let repaired = sqlx::query(
            "UPDATE rex_pane_bindings SET program_pid=40, rex_block_id=? WHERE agent_session_id=?",
        )
        .bind("block:019c0000-0000-7000-8000-00000000aa08")
        .bind(SESSION)
        .execute(&mut db)
        .await
        .unwrap();
        assert_eq!(repaired.rows_affected(), 1);
        db.close().await.unwrap();
        assert_eq!(services.live_terminal_status(&target).await, Presence::Live);
        assert!(!services.registry.has_unreadable_panes());
        assert!(!services.registry.is_saved_pane_unreadable(&target));
        recipient.finish(&[]).await;
    }
}

#[tokio::test]
async fn enabling_nudges_does_not_admit_a_managed_recipient() {
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let sessions = enroll(&recipient).await;
    let mut registrar = compose(&mut recipient, &fake, &sessions);
    registrar.services.nudge_enabled = true;
    assert_eq!(registrar.bind(request).await, Err(Failure::NotAdmitted));
    assert!(registrar.services.registry.get(&target).is_none());
    assert_eq!(
        registrar.services.live_terminal_status(&target).await,
        Presence::Live
    );
    assert!(fake.state().sent.is_empty());
    recipient.finish(&[]).await;
}

#[tokio::test]
async fn a_new_delivery_rechecks_the_original_claim_and_loads_after_the_terminal_is_gone() {
    for source in ["inspect", "unreachable", "ancestry", "ps", "open"] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        fake.state().failure = Some(source);
        if source == "open" {
            fake.state().open_chat = OpenChat::NoAnswer;
        }
        assert!(
            registrar
                .bind(request)
                .await
                .unwrap_err()
                .leaves_presence_uncertain()
        );
        deferred(&recipient).await;
        assert!(!recipient.rig.root.path().join("wire.jsonl").exists());
        fake.state().failure = None;
        match source {
            "inspect" => fake.state().closed = true,
            "unreachable" => fake.state().no_foreground = true,
            "ancestry" => fake.state().name = "sh".into(),
            "ps" | "open" => {
                fake.state().started = None;
                fake.state().failure = Some("unreachable");
            }
            _ => panic!("unrecognized fixture"),
        }
        // The wake itself must settle the claim on the first visit.
        assert!(
            matches!(
                recipient.wake(MessageDelivery::Auto).await,
                WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
            ),
            "{source}"
        );
        assert!(!registrar.services.registry.is_presence_unknown(&target));
        assert_eq!(
            registrar.services.live_terminal_status(&target).await,
            Presence::Absent
        );
        recipient.finish(&["session/load", "session/prompt"]).await;
    }
}

#[tokio::test]
async fn recovered_pane_blocks_a_second_writer_without_granting_nudge_access() {
    for source in ["inspect", "unreachable", "ancestry", "ps", "open"] {
        let (mut recipient, fake, request) = pane_recipient().await;
        let target = request.session.clone();
        let sessions = enroll(&recipient).await;
        let registrar = compose(&mut recipient, &fake, &sessions);
        fake.state().failure = Some(source);
        if source == "open" {
            fake.state().open_chat = OpenChat::NoAnswer;
        }
        assert!(
            registrar
                .bind(request)
                .await
                .unwrap_err()
                .leaves_presence_uncertain()
        );
        deferred(&recipient).await;
        fake.state().failure = None;
        fake.state().open_chat = OpenChat::Is(target.session_id.clone());
        assert_eq!(
            registrar.services.live_terminal_status(&target).await,
            Presence::Live,
            "{source}"
        );
        assert!(registrar.services.registry.get(&target).is_none());
        assert_eq!(
            recipient.wake(MessageDelivery::Auto).await,
            WakeTierOutcome::NotMine
        );
        recipient.finish(&[]).await;
    }
}

async fn save_other_pane(recipient: &Recipient) -> workspace_ids::SessionRef {
    let healthy = mail_target_for(MACHINE, "other-chat");
    let store = recipient.loader.credentials.get().unwrap();
    {
        let mut store = store.lock().await;
        let mut pane = store.rex_panes().await.unwrap().panes.pop().unwrap();
        let write = SessionCredentialWrite::new(
            "019c0000-0000-7000-8000-00000000aa10".parse().unwrap(),
            healthy.machine_id.clone(),
            ORG.to_owned(),
            ENROLLMENT.to_owned(),
            WORKSPACE.parse().unwrap(),
            pane.agent_program,
            String::from(recipient.rig.target.endpoint.service_id.clone()),
            String::from(recipient.rig.target.endpoint.endpoint_id.clone()),
            healthy.session_id.clone(),
            vec![1, 2, 3, 4],
        )
        .unwrap();
        store
            .save_session_credential(&write, recipient.rig.clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        pane.session = healthy.clone();
        pane.binding_id = "019c0000-0000-7000-8000-00000000aa11".parse().unwrap();
        pane.rex_block_id = "block:019c0000-0000-7000-8000-00000000aa12".into();
        pane.program_pid = 42;
        store.save_rex_pane(&pane).await.unwrap();
    }

    healthy
}

#[tokio::test]
async fn another_chats_malformed_block_does_not_stop_a_sleeping_load() {
    let (mut recipient, fake, request) = pane_recipient().await;
    let target = request.session.clone();
    let sessions = enroll(&recipient).await;
    let registrar = compose(&mut recipient, &fake, &sessions);
    assert_eq!(registrar.bind(request).await, Err(Failure::NotAdmitted));
    let other = save_other_pane(&recipient).await;
    let mut db = database(&recipient).await;
    let damaged =
        sqlx::query("UPDATE rex_pane_bindings SET rex_block_id='invalid' WHERE agent_session_id=?")
            .bind(other.session_id.as_str())
            .execute(&mut db)
            .await
            .unwrap();
    assert_eq!(damaged.rows_affected(), 1);
    db.close().await.unwrap();
    let store = recipient.loader.credentials.get().unwrap();
    let mut store = store.lock().await;
    let prior = store
        .rex_panes()
        .await
        .unwrap()
        .panes
        .into_iter()
        .find(|p| p.session == target)
        .unwrap();
    assert!(store.remove_rex_pane(prior.binding_id).await.unwrap());
    drop(store);

    let services = compose(&mut recipient, &fake, &sessions).services;
    assert_eq!(
        services.live_terminal_status(&other).await,
        Presence::Unknown
    );
    assert_eq!(
        services.live_terminal_status(&target).await,
        Presence::Absent
    );
    assert!(matches!(
        recipient.wake(MessageDelivery::Auto).await,
        WakeTierOutcome::Handled(Ok(WakeHandoverOutcome::Accepted { .. }))
    ));
    recipient.finish(&["session/load", "session/prompt"]).await;
}

#[tokio::test]
async fn a_disabled_interactive_pane_stays_presence_only_after_reloading_credentials() {
    let (mut recipient, fake, mut request) = pane_recipient().await;
    let sessions = enroll(&recipient).await;
    let registrar = compose(&mut recipient, &fake, &sessions);
    let target = mail_target_for(MACHINE, "interactive-pane");
    let store = recipient.loader.credentials.get().unwrap();
    let mut store = store.lock().await;
    let program = store
        .lookup_session_credential_by_agent_session_id(&request.session.session_id)
        .await
        .unwrap()
        .unwrap()
        .agent_program;
    let write = SessionCredentialWrite::new(
        "019c0000-0000-7000-8000-00000000aa14".parse().unwrap(),
        target.machine_id.clone(),
        ORG.to_owned(),
        ENROLLMENT.to_owned(),
        WORKSPACE.parse().unwrap(),
        program,
        String::from(recipient.rig.target.endpoint.service_id.clone()),
        String::from(recipient.rig.target.endpoint.endpoint_id.clone()),
        target.session_id.clone(),
        vec![1, 2, 3, 4],
    )
    .unwrap();
    store
        .save_session_credential(&write, recipient.rig.clock.utc_now().timestamp_millis())
        .await
        .unwrap();
    drop(store);
    request.session = target.clone();
    assert_eq!(registrar.bind(request).await, Err(Failure::FeatureDisabled));
    let restarted = compose(&mut recipient, &fake, &sessions);
    for service in [&registrar.services, &restarted.services] {
        assert_eq!(service.live_terminal_status(&target).await, Presence::Live);
        assert!(service.registry.get(&target).is_none());
        assert!(
            matches!(service.registry.report().as_slice(), [(saved, chat)]
            if saved == &target && matches!(chat.state,RexChatState::NotBound(RexNudgeOutcome::Unavailable(Failure::FeatureDisabled))))
        );
    }
    recipient.finish(&[]).await;
}
