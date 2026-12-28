//! The caller's reply can expire independently of ACP, Register or the local log.
use super::{
    Action, CommandRequest, CommandResponse, Ending, ReadSessionDirectory, Scenario,
    SessionCommandPort,
    daily_driver_fixture::frames,
    faults::{Case, central_rows, reconnect, take_down},
    run,
};
use router_clock::RuntimeClock;
use sqlx::Connection;
use std::time::Duration;
use switchboard_session_log::{CommandEndOutcome, CommandEvent, SessionLogEventPayload as Payload};
use tokio::net::UnixListener;

#[tokio::test]
async fn caller_dropped_at_agent_still_gets_a_saved_fork() {
    Box::pin(run(Scenario::AgentCallerDropped)).await;
}

#[tokio::test]
async fn caller_dropped_at_register_still_gets_a_saved_fork() {
    Box::pin(run(Scenario::RegistrationCallerDropped)).await;
}

#[tokio::test]
async fn caller_dropped_offline_still_gets_a_saved_fork() {
    Box::pin(run(Scenario::OfflineCallerDropped)).await;
}

#[tokio::test]
async fn caller_dropped_at_binding_still_gets_a_saved_fork() {
    Box::pin(run(Scenario::BindingCallerDropped)).await;
}

#[tokio::test]
async fn caller_dropped_after_failed_save_still_gets_a_saved_fork() {
    Box::pin(run(Scenario::SaveCallerDropped)).await;
}

fn fork() -> Action {
    Action::ForkSession { cut_item_id: None }
}

fn assert_pending(answer: CommandResponse) {
    assert!(
        matches!(
            answer,
            CommandResponse::Answered {
                ending: Ending::MayHaveHappened { .. },
                ..
            }
        ),
        "{answer:?}"
    );
}

impl Case<'_> {
    pub(super) async fn wait_for_agent(&self, scenario: Scenario) {
        let socket = UnixListener::bind(self.path.with_extension("sock")).unwrap();
        let request = (self.command)(fork());
        let peer = {
            let mut caller =
                std::pin::pin!(self.service.submit_command(self.driver, request.clone()));
            let (peer, _) = tokio::select! {
                result=&mut caller=>panic!("answered before fork {result:?}"),
                peer=socket.accept()=>peer.unwrap(),
            };
            assert!(matches!(
                self.send(Action::RenameSession {
                    title: "during ACP".into()
                })
                .await,
                Ending::Renamed { .. }
            ));
            if matches!(scenario, Scenario::HeldFork) {
                self.service.stop_forks().await;
                assert_pending(caller.await);
                assert!(central_rows(self.central, "child-session").await.is_empty());
                return;
            }
            if matches!(scenario, Scenario::LateAgent) {
                self.clock.advance(Duration::from_secs(60)).unwrap();
                assert_pending(caller.await);
            }
            peer
        };
        self.clock
            .advance(Duration::from_secs(
                if matches!(scenario, Scenario::LateAgent) {
                    60
                } else {
                    120
                },
            ))
            .unwrap();
        drop(peer);
        self.assert_saved_fork(request).await;
    }

    pub(super) async fn wait_for_registration(&mut self, scenario: Scenario) {
        let slot = self.supervisor.registration_slot();
        let (arrived, release) = slot.get().unwrap().hold_before_initial_register_for_test();
        let request = (self.command)(fork());
        let offline = matches!(
            scenario,
            Scenario::DroppedLink | Scenario::OfflineCallerDropped
        );
        let dropped = matches!(
            scenario,
            Scenario::RegistrationCallerDropped | Scenario::OfflineCallerDropped
        );
        let mut caller = Box::pin(self.service.submit_command(self.driver, request.clone()));
        tokio::select! {
            result=&mut caller=>panic!("answered before registration {result:?}"),
            ready=arrived=>ready.unwrap(),
        }
        if offline {
            take_down(self.central, self.mac).await;
            release.send(()).unwrap();
            if dropped {
                drop(caller);
            } else {
                self.clock.advance(Duration::from_secs(60)).unwrap();
                assert_pending(caller.await);
            }
            assert!(central_rows(self.central, "child-session").await.is_empty());
            reconnect(self.central, self.mac, self.clock).await;
        } else {
            // Put the normal Register RPC across the reply deadline, while
            // staying inside the ordinary work link's own call budget.
            self.clock.advance(Duration::from_secs(55)).unwrap();
            let owner = self
                .central
                .host
                .central(&self.central.organization_id)
                .await
                .unwrap();
            let mut held = owner
                .runtime()
                .pause_points()
                .hold_central(fleet_runtime::PausePoint::BeforeSessionTransaction);
            release.send(()).unwrap();
            held.until_held().await;
            if dropped {
                drop(caller);
            } else {
                self.clock.advance(Duration::from_secs(5)).unwrap();
                assert_pending(caller.await);
            }
            held.release();
        }
        self.assert_saved_fork(request).await;
    }

    pub(super) async fn wait_for_local_save(&self, scenario: Scenario) {
        let path = self.path.with_file_name("history.sqlite");
        let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", path.display()))
            .await
            .unwrap();
        let trigger = if matches!(
            scenario,
            Scenario::ChildBindingDeadline | Scenario::BindingCallerDropped
        ) {
            "CREATE TRIGGER hold_fork BEFORE UPDATE OF central_session_id ON session_headers
             WHEN NEW.agent_session_id='child-session' BEGIN SELECT RAISE(ABORT,'binding held'); END"
        } else {
            "CREATE TRIGGER hold_fork BEFORE INSERT ON session_events
             WHEN NEW.event_kind='forked' BEGIN SELECT RAISE(ABORT,'receipt held'); END"
        };
        sqlx::query(trigger).execute(&mut db).await.unwrap();
        let request = (self.command)(fork());
        {
            let mut caller =
                std::pin::pin!(self.service.submit_command(self.driver, request.clone()));
            tokio::select! {
                result=&mut caller=>panic!("answered before registration {result:?}"),
                ()=self.steps.answered.notified()=>{}
            }
            let first = self.clock.monotonic_now().after(Duration::from_millis(100));
            self.clock.not_due_check_now(first).await;
            if matches!(
                scenario,
                Scenario::ChildBindingDeadline | Scenario::FinalSaveFailed
            ) {
                self.clock.advance(Duration::from_secs(60)).unwrap();
                assert_pending(caller.await);
            } else {
                self.clock.advance(Duration::from_millis(100)).unwrap();
            }
        }
        let next = self.clock.monotonic_now().after(Duration::from_millis(200));
        self.clock.not_due_check_now(next).await;
        assert!(
            self.directory
                .locate(&"child-session".parse().unwrap())
                .await
                .is_some()
        );
        sqlx::query("DROP TRIGGER hold_fork")
            .execute(&mut db)
            .await
            .unwrap();
        self.clock.advance(Duration::from_millis(200)).unwrap();
        self.assert_saved_fork(request).await;
    }

    pub(super) async fn assert_saved_fork(&self, request: CommandRequest) {
        for _ in 0..100_000 {
            let events = self
                .writer
                .request_events(self.key, request.request_id.as_str())
                .await
                .unwrap();
            if !matches!(
                events.last().map(|row| &row.record.payload),
                Some(Payload::Command {
                    command: CommandEvent::Ended {
                        outcome: CommandEndOutcome::Done
                    }
                })
            ) {
                tokio::task::yield_now().await;
                continue;
            }
            assert_eq!(events.len(), 4);
            assert!(matches!(events[2].record.payload, Payload::Forked { .. }));
            let answer = self
                .service
                .submit_command(self.driver, request.clone())
                .await;
            let CommandResponse::Answered {
                ending:
                    Ending::Forked {
                        child,
                        event_number,
                    },
                ..
            } = &answer
            else {
                panic!("{answer:?}")
            };
            assert_eq!(*event_number, events[3].event_number);
            assert_eq!(child.session_id.as_str(), "child-session");
            assert_eq!(
                self.service
                    .submit_command(self.driver, request.clone())
                    .await,
                answer
            );
            let status = self
                .service
                .query_request_status(
                    self.driver,
                    switchboard_session_calls::RequestStatusRequest {
                        address: request.address,
                        request_id: request.request_id,
                        read_version: request.read_version,
                    },
                )
                .await;
            assert!(
                matches!(status, switchboard_session_calls::RequestStatusResponse::Answered {
                outcome: switchboard_session_calls::RequestStatusOutcome::OnRecord {
                    event_number: saved_number, standing: switchboard_session_calls::RequestStanding::Ended, ..
                }, ..
            } if saved_number == events[0].event_number)
            );
            let entry = self.directory.locate(&child.session_id).await.unwrap();
            let head = self.writer.head(&entry.log_key).await.unwrap().unwrap();
            assert_eq!(
                head.central_session_id.as_ref(),
                Some(&child.central_session_id)
            );
            assert_eq!(head.history_id.as_str(), child.history_id.as_str());
            assert!(
                self.store
                    .lock()
                    .await
                    .list_sessions(&self.parent.endpoint)
                    .await
                    .unwrap()
                    .iter()
                    .any(|row| row.target == self.child())
            );
            assert_eq!(central_rows(self.central, "child-session").await.len(), 1);
            assert!(
                self.central
                    .host
                    .list_registered_sessions_for_test(&self.central.organization_id)
                    .await
                    .unwrap()
                    .contains(&child.central_session_id)
            );
            assert_eq!(
                self.supervisor
                    .registration_slot()
                    .get()
                    .unwrap()
                    .end_calls_for_test(),
                0
            );
            let recorded = frames(self.path);
            assert_eq!(
                recorded
                    .iter()
                    .filter(|v| v["method"] == "session/fork")
                    .count(),
                1
            );
            assert!(!recorded.iter().any(|v| v["method"] == "session/close"));
            return;
        }
        panic!("no durable fork answer");
    }
}
