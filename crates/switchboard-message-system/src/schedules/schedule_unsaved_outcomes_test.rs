use super::*;
#[tokio::test]
async fn forty_runs_due_at_one_mark_all_start() {
    // Arrange
    let mac = Mac::running().await;

    // Act: none of them ends while the others are offered.
    let mut refused = Vec::new();
    for ordinal in 1..=40 {
        if mac.offer(&hour_long(ordinal)).await != StartScheduleRunAdmission::Accepted {
            refused.push(ordinal);
        }
    }
    mac.settle().await;

    // Assert
    assert_eq!(refused, Vec::<u16>::new());
    assert_eq!(mac.session.accepted.load(Ordering::SeqCst), 40);
    mac.stop().await;
}

#[tokio::test]
async fn an_end_is_saved_although_its_start_reached_central_before_the_disk() {
    // Arrange: Central hears of the accepted turn directly, because the disk refuses it. Then
    // the disk works again and the link is gone.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::RefusesWrites);
    mac.offer(&start).await;
    mac.settle().await;
    assert_eq!(mac.central.knows(&start), [accepted(&start)]);
    mac.link_takes(0);
    mac.disk.is(DiskState::Works);

    // Act: the turn ends, and the Router stops.
    mac.session.finish.notify_one();
    mac.settle().await;
    let stopped = mac.stop().await;

    // Assert: Central knows the start, and the next Router has the end to report.
    assert_eq!(
        stopped.saved(&start).await,
        [ScheduleRunOutcome::finished()]
    );
}

#[tokio::test]
async fn an_end_that_comes_while_its_start_is_on_the_wire_is_not_stranded() {
    // Arrange: the disk refuses, and the report of the start hangs on the wire.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::RefusesWrites);
    mac.central
        .wire
        .forget_permits(tokio::sync::Semaphore::MAX_PERMITS);
    mac.offer(&start).await;
    mac.settle().await;

    // Act: the run ends meanwhile, Central takes the start and nothing more, the disk recovers.
    mac.session.finish.notify_one();
    mac.settle().await;
    mac.link_takes(1);
    mac.central.wire.add_permits(1);
    mac.settle().await;
    assert_eq!(mac.central.knows(&start), [accepted(&start)]);
    mac.disk.is(DiskState::Works);
    let stopped = mac.stop().await;

    // Assert
    assert_eq!(
        stopped.saved(&start).await,
        [ScheduleRunOutcome::finished()]
    );
}

#[tokio::test]
async fn an_end_reaches_central_while_the_disk_can_be_neither_read_nor_written() {
    // Arrange: the start is on disk and known to Central.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.offer(&start).await;
    mac.settle().await;
    mac.disk.is(DiskState::Dead);

    // Act
    mac.session.finish.notify_one();
    mac.settle().await;

    // Assert: at once, without a second passing.
    assert_eq!(mac.central.knows(&start), whole_run(&start));
    mac.stop().await;
}

#[tokio::test]
async fn a_stop_tells_central_what_a_dead_disk_does_not_take() {
    // Arrange: a whole run that neither the disk nor Central could take.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes(0);
    mac.disk.is(DiskState::Dead);
    mac.offer(&start).await;
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act: the link comes back just before the stop.
    mac.link_takes(LINK_UP);
    let stopped = mac.stop().await;

    // Assert
    assert_eq!(stopped.central.knows(&start), whole_run(&start));
}

#[tokio::test]
async fn a_stop_lets_a_slow_central_finish_its_answers() {
    for disk in [DiskState::Dead, DiskState::Locked] {
        // Arrange: a whole run that nobody has, and a Central that needs 1.2 seconds each time.
        let mac = Mac::running().await;
        let start = hour_long(1);
        mac.link_takes(0);
        mac.disk.is(disk);
        mac.offer(&start).await;
        mac.session.finish.notify_one();
        mac.settle().await;
        mac.central.answers_in(Duration::from_millis(1_200));
        mac.link_takes(LINK_UP);

        // Act
        let stopped = mac.stop().await;

        // Assert
        assert_eq!(stopped.central.knows(&start), whole_run(&start), "{disk:?}");
    }
}

#[tokio::test]
async fn an_end_nobody_takes_is_offered_again_at_a_pace() {
    // Arrange: Central takes the start and nothing more, and the disk takes nothing.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.disk.is(DiskState::Dead);
    mac.link_takes(1);
    mac.offer(&start).await;
    mac.session.finish.notify_one();
    mac.settle().await;
    let asked = mac.central.asked.load(Ordering::SeqCst);

    // Act: nothing changes for a minute.
    mac.pass_seconds(60).await;

    // Assert: at most one offer for each round of five seconds.
    let again = mac.central.asked.load(Ordering::SeqCst) - asked;
    assert!((1..=13).contains(&again), "{again} offers in a minute");
    mac.stop().await;
}

#[tokio::test]
async fn a_stop_waits_a_moment_for_the_disk_to_take_an_unsaved_end() {
    // Arrange: a finished turn whose end the disk refuses, with no link to Central.
    let mac = Mac::running().await;
    let start = hour_long(1);
    mac.link_takes(0);
    mac.offer(&start).await;
    mac.settle().await;
    mac.disk.is(DiskState::RefusesWrites);
    mac.session.finish.notify_one();
    mac.settle().await;

    // Act: the disk takes writes again two seconds into the stop.
    let disk = mac.disk.clone();
    let clock = mac.clock.clone();
    let recovers = clock.monotonic_now().after(Duration::from_secs(2));
    let recovery = tokio::spawn(async move {
        clock.sleep_until(recovers).await;
        disk.is(DiskState::Works);
    });
    let stopped = mac.stop().await;
    recovery.await.unwrap();

    // Assert
    assert_eq!(stopped.saved(&start).await, whole_run(&start));
}

#[tokio::test]
async fn a_stop_with_forty_runs_on_a_locked_disk_still_tells_central_in_time() {
    // Arrange: every call to the disk costs a second, and the link was gone until now.
    let mac = Mac::running().await;
    mac.link_takes(0);
    let starts: Vec<_> = (1..=40).map(hour_long).collect();
    for start in &starts {
        mac.offer(start).await;
    }
    mac.settle().await;
    mac.disk.is(DiskState::Locked);
    for _ in &starts {
        mac.session.finish.notify_one();
        mac.settle().await;
    }
    mac.link_takes(LINK_UP);

    // Act
    let stopped = mac.stop().await;

    // Assert: inside the five seconds after which the link unit is cut off.
    assert!(stopped.took < UNIT_IS_CUT_OFF, "{:?}", stopped.took);
    for start in &starts {
        assert_eq!(stopped.central.knows(start), whole_run(start));
    }
}

#[tokio::test]
async fn a_run_that_neither_the_disk_nor_central_took_is_named_in_the_log_in_time() {
    for disk in [DiskState::Dead, DiskState::Locked] {
        // Arrange: one run with its end unsaved, and one that is safe.
        let named = NamedInTheLog::default();
        let _log = tracing::subscriber::set_default(named.clone());
        let mac = Mac::running().await;
        let (safe, lost) = (hour_long(1), hour_long(2));
        mac.offer(&safe).await;
        mac.session.finish.notify_one();
        mac.settle().await;
        mac.offer(&lost).await;
        mac.settle().await;
        mac.link_takes(0);
        mac.disk.is(disk);
        mac.session.finish.notify_one();
        mac.settle().await;

        // Act
        let stopped = mac.stop().await;

        // Assert
        assert!(
            stopped.took < UNIT_IS_CUT_OFF,
            "{disk:?}: {:?}",
            stopped.took
        );
        assert_eq!(*named.0.lock().unwrap(), [lost.run_id.as_str()], "{disk:?}");
    }
}
