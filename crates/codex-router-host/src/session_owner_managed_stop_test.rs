//! Exercise the save handoff shared by both managed pool retirement callbacks.
use super::*;
use crate::external_provider_supervisor::ManagedDoorSaves;
use std::sync::atomic::{AtomicBool, Ordering};
use switchboard_harness_controller::external_provider_supervisor::account_doors::Door;

fn register_workers(fixture: &StopFixture, saves: &ManagedDoorSaves) -> [Door; 2] {
    fixture.turns.each_ref().map(|turn| {
        let door = fixture
            .supervisor
            .test_state()
            .for_session(&turn.session.target)
            .unwrap();
        saves.register(&door);
        door
    })
}

#[tokio::test(flavor = "current_thread")]
async fn managed_stop_takes_over_waiting_retirements_without_restarting_their_warnings() {
    within_steps(
        2_000_000,
        "retirement already waiting for the writer",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let fixture = two_endpoints().await;
            let saves = ManagedDoorSaves::default();
            let workers = register_workers(&fixture, &saves);
            let failed = AtomicBool::new(false);
            fixture.turns[0].release_connection.cancel();
            let mut retiring =
                futures_util::future::join_all(workers.map(|door| saves.retire(door, &failed)));
            while !fixture
                .turns
                .iter()
                .all(|turn| turn.connection_stopped.is_cancelled())
            {
                assert!(futures_util::poll!(&mut retiring).is_pending());
                tokio::task::yield_now().await;
            }
            fixture.clock.advance(Duration::from_secs(10)).unwrap();
            assert!(futures_util::poll!(&mut retiring).is_pending());
            assert_backlogs(&mut lines, WAITING, &fixture.turns, 10_000);
            saves.begin_endpoint_stop();
            retiring.await;
            assert!(!failed.load(Ordering::Acquire));

            let stop_now = CancellationToken::new();
            let mut drain = Box::pin(saves.finish_saves(&stop_now));
            assert!(futures_util::poll!(&mut drain).is_pending());
            drop(fixture.held);
            drain.await;
            fixture.gate.finish().await;
            for turn in &fixture.turns {
                turn.assert_saved(&fixture.log).await;
            }
            let saved = stop_lines(&mut lines);
            assert_eq!(saved.len(), 2, "{saved:?}");
            assert!(
                saved
                    .iter()
                    .all(|(level, line)| *level == tracing::Level::INFO && line.contains(SAVED))
            );
        },
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn managed_stop_keeps_a_timed_out_worker_in_the_second_request_report() {
    within_steps(
        2_000_000,
        "managed worker outlives its program deadline",
        async {
            let (sender, mut lines) = mpsc::unbounded_channel();
            let _subscriber = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(RecordEvents(sender)),
            );
            let fixture = two_endpoints().await;
            let saves = ManagedDoorSaves::default();
            let workers = register_workers(&fixture, &saves);
            let failed = AtomicBool::new(false);
            saves.begin_endpoint_stop();
            let mut retiring =
                futures_util::future::join_all(workers.map(|door| saves.retire(door, &failed)));
            // The pools track retirements in their own tasks. Only the supervisor's
            // wait for those tasks expires. The first connection is still blocked.
            let mut deadline = Box::pin(router_clock::timeout(
                fixture.clock.as_ref(),
                Duration::from_secs(15),
                &mut retiring,
            ));
            while !fixture
                .turns
                .iter()
                .all(|turn| turn.connection_stopping.is_cancelled())
            {
                assert!(futures_util::poll!(&mut deadline).is_pending());
                tokio::task::yield_now().await;
            }
            fixture.clock.advance(Duration::from_secs(15)).unwrap();
            assert!(deadline.await.is_err());
            assert!(!fixture.turns[0].connection_stopped.is_cancelled());
            let stop_now = CancellationToken::new();
            let mut drain = Box::pin(saves.finish_saves(&stop_now));
            assert!(futures_util::poll!(&mut drain).is_pending());
            fixture.clock.advance(Duration::from_secs(10)).unwrap();
            assert!(futures_util::poll!(&mut drain).is_pending());
            assert_backlogs(&mut lines, WAITING, &fixture.turns, 25_000);
            fixture.turns[0].release_connection.cancel();
            retiring.await;
            assert!(!failed.load(Ordering::Acquire));
            stop_now.cancel();
            assert!(futures_util::poll!(&mut drain).is_pending());
            assert_backlogs(&mut lines, LOST, &fixture.turns, 25_000);
            drop(fixture.held);
            drain.await;
            fixture.gate.finish().await;
            assert!(stop_lines(&mut lines).is_empty());
        },
    )
    .await;
}
