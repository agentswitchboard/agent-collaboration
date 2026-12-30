use super::*;

/// Oracle: §11.2's linearization. With two messages queued, the second
/// can't be claimed into flight or committed while the first is in flight;
/// it becomes the head once the first's turn ends.
#[test]
fn a_second_message_waits_until_the_first_ends() {
    // Arrange
    let mut effects = Vec::new();
    let mut cell = step(
        &live_with_one_queued(),
        SessionCellEvent::Enqueue {
            operation: operation("b"),
        },
        &mut effects,
    );
    cell = step(
        &cell,
        SessionCellEvent::Commit { sequence: 0 },
        &mut effects,
    );
    cell = step(&cell, SessionCellEvent::Claim { sequence: 1 }, &mut effects);

    // Act
    let while_first_in_flight =
        SessionCellMachine::transition(&cell, SessionCellEvent::Commit { sequence: 1 });
    cell = step(
        &cell,
        SessionCellEvent::StartSendClaimed { sequence: 0 },
        &mut effects,
    );
    cell = step(
        &cell,
        SessionCellEvent::MarkCommitted {
            sequence: 0,
            transport_open: true,
            turn: turn(1),
        },
        &mut effects,
    );
    cell = step(
        &cell,
        SessionCellEvent::TurnEnded {
            turn: turn(1),
            outcome: SentOutcome::Applied,
        },
        &mut effects,
    );
    let after_first_ends =
        SessionCellMachine::transition(&cell, SessionCellEvent::Commit { sequence: 1 });

    // Assert
    assert_eq!(
        while_first_in_flight.map(|_| ()),
        Err(TransitionError::Domain(SessionCellRefusal::NotHead))
    );
    assert!(after_first_ends.is_ok(), "{after_first_ends:?}");
}

/// Oracle: design note §11.2 ("enqueue{op}: lifecycle Loading{g} or
/// Live{g}"; "the next accepted load opens a fresh Line{epoch: g+1}") and the
/// accepted door rule: a message arriving while the session loads joins the
/// run's line, and commits only once the run is Live.
#[test]
fn a_message_arriving_while_the_session_loads_joins_the_line_and_commits_once_live() {
    // Arrange
    let mut effects = Vec::new();
    let loading = step(
        &SessionCell::fresh(),
        SessionCellEvent::LoadRequested {
            via: RestoreVia::Load,
            attempt: load(1),
        },
        &mut effects,
    );

    // Act
    let queued = SessionCellMachine::transition(
        &loading,
        SessionCellEvent::Enqueue {
            operation: operation("a"),
        },
    );
    let (queued, _) = queued.expect("the message joins the loading run's line");
    let held = step(
        &queued,
        SessionCellEvent::Claim { sequence: 0 },
        &mut effects,
    );
    let early_commit =
        SessionCellMachine::transition(&held, SessionCellEvent::Commit { sequence: 0 });
    let live = step(
        &held,
        SessionCellEvent::Loaded { attempt: load(1) },
        &mut effects,
    );
    let commit = SessionCellMachine::transition(&live, SessionCellEvent::Commit { sequence: 0 });

    // Assert
    assert!(
        matches!(
            early_commit,
            Err(TransitionError::Domain(SessionCellRefusal::NotLive))
        ),
        "nothing commits before the run is Live: {early_commit:?}"
    );
    assert!(commit.is_ok(), "the message commits once Live: {commit:?}");
    assert_eq!(live.entries.len(), 1, "the loaded run kept the message");
}

/// Oracle: R14's one outcome per message: a load that fails ends every
/// message waiting in its run's line not sent, "the session couldn't be
/// loaded", and the session is NotLoaded.
#[test]
fn a_failed_load_ends_its_waiting_messages_not_sent() {
    // Arrange
    let mut effects = Vec::new();
    let loading = step(
        &SessionCell::fresh(),
        SessionCellEvent::LoadRequested {
            via: RestoreVia::Load,
            attempt: load(1),
        },
        &mut effects,
    );
    let queued = step(
        &loading,
        SessionCellEvent::Enqueue {
            operation: operation("a"),
        },
        &mut effects,
    );
    effects.clear();

    // Act
    let failed = step(
        &queued,
        SessionCellEvent::LoadFailed { attempt: load(1) },
        &mut effects,
    );

    // Assert
    assert!(matches!(
        failed.lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    assert!(failed.entries.is_empty(), "no message is left waiting");
    assert_eq!(
        effects,
        vec![SessionCellEffect::Entry {
            sequence: 0,
            operation: operation("a"),
            effect: QueuedEntryEffect::SettleNotSent(NotSentReason::LoadFailed),
        }]
    );
    assert_eq!(
        NotSentReason::LoadFailed.human_phrase(),
        "the session couldn't be loaded"
    );
}

/// Oracle: design note §3.5 and §11.2: every prompt runs as the session's
/// one turn. A direct prompt opens it only while the session is Live and no
/// queued message is in flight; while it runs, the line's head waits; its
/// end frees the line.
#[test]
fn a_direct_prompt_holds_the_turn_until_it_ends() {
    // Arrange
    let cell = live_with_one_queued();
    let mut effects = Vec::new();

    // Act
    let direct = step(
        &cell,
        SessionCellEvent::PromptStarted { turn: turn(7) },
        &mut effects,
    );
    let blocked = SessionCellMachine::transition(&direct, SessionCellEvent::Commit { sequence: 0 });
    let second =
        SessionCellMachine::transition(&direct, SessionCellEvent::PromptStarted { turn: turn(8) });
    let ended = step(
        &direct,
        SessionCellEvent::TurnEnded {
            turn: turn(7),
            outcome: SentOutcome::Applied,
        },
        &mut effects,
    );
    let commit = SessionCellMachine::transition(&ended, SessionCellEvent::Commit { sequence: 0 });
    let not_loaded = SessionCellMachine::transition(
        &SessionCell::fresh(),
        SessionCellEvent::PromptStarted { turn: turn(9) },
    );

    // Assert
    assert!(matches!(direct.turn, SessionTurn::Running { .. }));
    assert_eq!(
        blocked,
        Err(TransitionError::Domain(SessionCellRefusal::NotHead))
    );
    assert_eq!(
        second,
        Err(TransitionError::Domain(SessionCellRefusal::Turn(
            SessionTurnRefusal::TurnRunning
        )))
    );
    assert!(
        commit.is_ok(),
        "the head commits once the turn ends: {commit:?}"
    );
    assert_eq!(
        not_loaded,
        Err(TransitionError::Domain(SessionCellRefusal::Lifecycle(
            SessionLifecycleRefusal::NotLoaded
        )))
    );
}

/// Oracle: the accepted door rule (waiting messages end not sent "provider
/// connection closed" when their connection retires); a sent message keeps
/// its turn.
#[test]
fn a_closed_connection_ends_its_waiting_messages() {
    // Arrange
    let cell = live_with_one_queued();
    let mut effects = Vec::new();

    // Act
    let closed = step(&cell, SessionCellEvent::ConnectionClosed, &mut effects);

    // Assert
    assert!(closed.entries.is_empty(), "no message is left waiting");
    assert_eq!(
        effects,
        vec![SessionCellEffect::Entry {
            sequence: 0,
            operation: operation("a"),
            effect: QueuedEntryEffect::SettleNotSent(NotSentReason::ProviderConnectionClosed),
        }]
    );
}
