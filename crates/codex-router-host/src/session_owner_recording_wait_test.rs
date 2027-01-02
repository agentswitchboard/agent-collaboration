//! Prompts in the line while the session log is behind, through the real owner, store and log.
use super::full_probe::full_receipt;
use super::*;
use provider_session_machines::session_owner::{
    EffectInProgress, SessionOwnerRefusal, SessionOwnerRejection,
};
use sqlx::{SqliteConnection, sqlite::SqliteConnectOptions};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Trouble {
    /// Another program holds the lock of the log.
    Locked,
    DiskFull,
}

fn queued(input: &OwnerInput) -> SessionOwnerCommand {
    SessionOwnerCommand::Prompt {
        input: input.clone(),
        admission: PromptAdmission::Queue,
    }
}

fn operation(input: &OwnerInput) -> OperationId {
    OperationId::try_from(input.operation.to_string()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_marked_just_before_the_log_is_locked_keeps_its_place_and_is_sent_once() {
    within_steps(
        4_000_000,
        "locked between the mark and the send",
        behind_after_the_mark(Trouble::Locked),
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_prompt_marked_just_before_the_disk_is_full_is_sent_when_there_is_room() {
    within_steps(
        4_000_000,
        "full between the mark and the send",
        behind_after_the_mark(Trouble::DiskFull),
    )
    .await;
}

async fn behind_after_the_mark(trouble: Trouble) {
    let (sender, mut lines) = mpsc::unbounded_channel();
    let _subscriber =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(RecordEvents(sender)));
    let (mut setup, log, log_path) = load_with_session_log(ScriptControls {
        work: ScriptedWork::HoldPromptReply,
        ..Default::default()
    })
    .await;
    let _reader = attach_after_load(&setup).await;
    let owner = setup.owner();
    let incarnation = owner.snapshots().borrow().owner.incarnation;
    let clock = setup.fixture.clock.clone();
    let board = ProviderIdentity::session_to_board(&setup.target).unwrap();
    let session = switchboard_session_events::session_log_input(&board);
    log.ensure_session(&session).await.unwrap();
    let first = setup.input(&owner, fixed_turn(91)).await;
    let second = setup.input(&owner, fixed_turn(92)).await;

    // The mark is accepted and not written: the store is held. Then the disk is full.
    let store = Arc::clone(&setup.fixture.store);
    let held_store = store.lock().await;
    let first_caller = start_delivery(&owner, first.clone(), queued(&first)).await;
    let second_caller = start_delivery(&owner, second.clone(), queued(&second)).await;
    setup
        .door
        .wait_for_accepted_mark_fixture(&setup.target, &operation(&first))
        .await
        .unwrap();
    let _trouble = held_by_test(());
    let mut other_program = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&log_path)
            .busy_timeout(Duration::from_secs(10)),
    )
    .await
    .unwrap();
    match trouble {
        Trouble::Locked => {
            sqlx::query("BEGIN IMMEDIATE")
                .execute(&mut other_program)
                .await
                .unwrap();
            assert_eq!(
                probe_save(&log, "other").await,
                Err(SessionLogCommitFailure::NotSaved(
                    RecordingBehindReason::Busy
                ))
            );
        }
        Trouble::DiskFull => {
            log.cap_file_pages_for_test(1).await.unwrap();
            full_receipt(&log, &session.session_key, &fixed_turn(90).0.to_string()).await;
        }
    }
    drop(held_store);

    let mut sessions = owner.snapshots();
    sessions
        .wait_for(|session| session.recording_wait_of(first.operation).is_some())
        .await
        .unwrap();
    let waiting = sessions.borrow().clone();
    assert_eq!(waiting.turn, SessionTurn::Idle);
    let line: Vec<_> = waiting
        .queue
        .iter()
        .map(|entry| (entry.input.clone(), entry.started))
        .collect();
    assert_eq!(line, [(first.clone(), false), (second.clone(), false)]);
    for input in [&first, &second] {
        let reason = waiting
            .recording_wait_of(input.operation)
            .unwrap()
            .waiting_reason();
        let cause = match trouble {
            Trouble::Locked => "file is busy",
            Trouble::DiskFull => "disk or session log is full",
        };
        assert!(reason.contains(cause), "{reason}");
    }
    // Whoever wants to start at once is told at once, and takes no place.
    let direct = setup.input(&owner, fixed_turn(93)).await;
    let refused = owner
        .start_delivery(
            direct.clone(),
            PreparedPrompt::plain(vec![PromptContent::text("direct".into()).unwrap()]),
            prompt(&direct),
        )
        .await;
    let Err(OwnerDoorError::Refused {
        rejection:
            SessionOwnerRejection::Refused(SessionOwnerRefusal::EffectInProgress(
                EffectInProgress::QueuedPrompts | EffectInProgress::PromptDispatch,
            )),
        ..
    }) = refused
    else {
        panic!("a direct prompt waits behind the line");
    };
    assert_eq!(owner.snapshots().borrow().queue.len(), 2);
    // A restart now would find a prompt that was not sent.
    loop {
        let saved = store.lock().await.inspect(&operation(&first)).await;
        if saved.unwrap().unwrap().stage == ProviderOperationStage::Admitted {
            break;
        }
        tokio::task::yield_now().await;
    }

    // Whoever reads the Router's log hears once that it waits, after 60 s. A full disk is tried
    // again long before.
    if trouble == Trouble::Locked {
        let notice_at =
            router_clock::ClockNow::monotonic_now(clock.as_ref()).after(Duration::from_secs(60));
        // Admitted is visible as soon as the store undoes the mark. The owner
        // still has to consume that answer and park the next dispatch.
        clock.not_due_check_now(notice_at).await;
        clock.advance(Duration::from_millis(59_999)).unwrap();
        clock.not_due_check_now(notice_at).await;
        assert_eq!(waits_told(&mut lines), Vec::<String>::new());
        clock.advance(Duration::from_millis(1)).unwrap();
        let mut told = Vec::new();
        while told.is_empty() {
            tokio::task::yield_now().await;
            told = waits_told(&mut lines);
        }
        assert_eq!(told.len(), 1);
        assert!(told[0].contains("busy") && told[0].contains(&first.operation.to_string()));
    }

    match trouble {
        Trouble::Locked => {
            sqlx::query("ROLLBACK")
                .execute(&mut other_program)
                .await
                .unwrap();
        }
        Trouble::DiskFull => log.cap_file_pages_for_test(u32::MAX).await.unwrap(),
    }
    let mut taken = Vec::new();
    for (input, caller) in [(&first, first_caller), (&second, second_caller)] {
        let offered = loop {
            tokio::select! {
                biased;
                event = setup.observe(|event| matches!(event, ScriptObservation::PromptTaken(_))) => {
                    break event;
                }
                () = async {
                    for _ in 0..50 {
                        tokio::task::yield_now().await;
                    }
                } => clock.advance(Duration::from_millis(50)).unwrap(),
            }
        };
        let ScriptObservation::PromptTaken(authorization) = offered else {
            panic!("the wait selects prompts that were taken")
        };
        taken.push(authorization.input_id);
        setup.script.finish_prompt(incarnation).unwrap();
        script::assert_prompt_end(input, caller.terminal.await.unwrap());
    }
    assert_eq!(taken, [first.input, second.input], "each once, in order");
    let ended = waits_told(&mut lines);
    match trouble {
        Trouble::Locked => {
            assert_eq!(ended.len(), 1, "{ended:?}");
            assert!(ended[0].contains("saved again"), "{ended:?}");
        }
        Trouble::DiskFull => assert_eq!(ended, Vec::<String>::new(), "a short wait is no news"),
    }
    setup.door.shutdown().await;
}

/// The lines about a prompt that waits, of all that the Router wrote.
fn waits_told(lines: &mut mpsc::UnboundedReceiver<(tracing::Level, String)>) -> Vec<String> {
    let mut told = Vec::new();
    while let Ok((_, line)) = lines.try_recv() {
        if line.contains("queued prompt") {
            told.push(line);
        }
    }
    told
}
