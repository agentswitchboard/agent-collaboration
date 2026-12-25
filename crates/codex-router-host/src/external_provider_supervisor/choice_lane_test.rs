//! A real lane and a second SQLite connection that controls which updates can land.
use super::*;
use crate::session_store_lane::{
    SessionStoreLane, SessionStoreSettlement, SessionStoreWaitError, SessionStoreWrite,
    UnsavedChoiceBook,
};
use hegel::generators as gs;
use provider_session_machines::session_owner::OwnerIncarnation;
use sqlx::Connection as _;
use switchboard_session_store::{SharedSessionStore, store_fixture::StoreFixture};
use switchboard_session_store_contracts::{
    ConfirmedSessionChoice::{Effort, Model},
    SessionStoreError,
};
use tokio_util::sync::CancellationToken;

const FAIL_ALL: &str =
    "CREATE TRIGGER fail_choice BEFORE UPDATE OF requested_model, requested_effort, requested_mode
    ON provider_session_records BEGIN SELECT RAISE(ABORT,'choice write failed'); END";
const FAIL_MODEL: &str = "CREATE TRIGGER fail_choice BEFORE UPDATE OF requested_model
    ON provider_session_records BEGIN SELECT RAISE(ABORT,'choice write failed'); END";
const FAIL_MODE: &str = "CREATE TRIGGER fail_choice BEFORE UPDATE OF requested_mode
    ON provider_session_records BEGIN SELECT RAISE(ABORT,'choice write failed'); END";
const FAIL_MODEL_AND_MODE: &str =
    "CREATE TRIGGER fail_choice BEFORE UPDATE OF requested_model, requested_mode
    ON provider_session_records BEGIN SELECT RAISE(ABORT,'choice write failed'); END";

struct Lane {
    book: UnsavedChoiceBook,
    fixture: StoreFixture<ManualClock>,
    target: SessionRef,
    db: sqlx::SqliteConnection,
    owner: OwnerIncarnation,
    lane: SessionStoreLane,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Lane {
    async fn open() -> Self {
        let fixture =
            StoreFixture::new(Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH))).await;
        let target = fixture.record_session("choices").await;
        let db = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new().filename(&fixture.path),
        )
        .await
        .unwrap();
        let owner = OwnerIncarnation(uuid::Uuid::now_v7());
        let book = UnsavedChoiceBook::default();
        let (lane, runner) = SessionStoreLane::with_choices(
            book.clone(),
            owner,
            target.clone(),
            Arc::new(SharedSessionStore::new(fixture.store.clone())),
            fixture.clock.clone(),
        );
        let stop = CancellationToken::new();
        let task = tokio::spawn(runner.run(stop.clone()));
        Self {
            book,
            fixture,
            target,
            db,
            owner,
            lane,
            stop,
            task,
        }
    }

    fn other_door(
        &self,
    ) -> (
        SessionStoreLane,
        crate::session_store_lane::SessionStoreLaneTask,
    ) {
        SessionStoreLane::with_choices(
            self.book.clone(),
            self.owner,
            self.target.clone(),
            Arc::new(SharedSessionStore::new(self.fixture.store.clone())),
            self.fixture.clock.clone(),
        )
    }

    async fn fault(&mut self, trigger: &'static str) {
        sqlx::query(trigger).execute(&mut self.db).await.unwrap();
    }

    async fn recover(&mut self) {
        sqlx::query("DROP TRIGGER fail_choice")
            .execute(&mut self.db)
            .await
            .unwrap();
    }

    async fn save(&self, write: SessionStoreWrite, failed: bool) {
        let result = self
            .lane
            .offer(self.owner, write)
            .unwrap()
            .settlement()
            .await;
        if failed {
            assert!(
                matches!(
                    result,
                    Err(SessionStoreWaitError::Store(
                        SessionStoreError::CommitOutcomeUnknown
                    ))
                ),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(
                    result,
                    Ok(SessionStoreSettlement::ModeSaved | SessionStoreSettlement::ChoiceSaved)
                ),
                "{result:?}"
            );
        }
    }

    async fn read(&self) -> Option<Box<ProviderSessionRecord>> {
        let SessionStoreSettlement::Setup(setup) = self
            .lane
            .read_setup(self.owner)
            .unwrap()
            .settlement()
            .await
            .unwrap()
        else {
            panic!("wrong setup receipt")
        };
        setup
    }

    async fn activate(&self, record: Box<ProviderSessionRecord>) {
        let operation = OperationId::generate();
        let mut store = self.fixture.store.lock().await;
        store
            .admit(ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: ProviderOperationKind::ConversationLoad,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: self.fixture.binding.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .unwrap();
        store.mark_may_have_dispatched(&operation, 0).await.unwrap();
        drop(store);
        let result = self
            .lane
            .offer(
                self.owner,
                SessionStoreWrite::ActivatedSession { operation, record },
            )
            .unwrap()
            .settlement()
            .await
            .unwrap();
        assert!(matches!(result, SessionStoreSettlement::Activated));
    }

    async fn stored(&self) -> ProviderSessionResumeInputs {
        self.fixture
            .store
            .lock()
            .await
            .session_record(&self.target)
            .await
            .unwrap()
            .unwrap()
            .resume
    }

    async fn close(self) -> StoreFixture<ManualClock> {
        self.stop.cancel();
        self.task.await.unwrap();
        self.fixture
    }
}

#[tokio::test]
async fn a_read_overlays_pending_choices_and_activation_cannot_revert_recovery() {
    let mut lane = Lane::open().await;
    lane.save(SessionStoreWrite::SaveChoice(Effort("old".into())), false)
        .await;
    lane.fault(FAIL_MODEL_AND_MODE).await;
    lane.save(SessionStoreWrite::SaveChoice(Model(OTHER.into())), true)
        .await;
    assert_eq!(lane.read().await.unwrap().resume.requested_effort, None);
    // Only model and mode writes are blocked. Effort must not pass the model.
    lane.save(SessionStoreWrite::SaveChoice(Effort("low".into())), true)
        .await;
    lane.save(SessionStoreWrite::SaveMode("plan".into()), true)
        .await;
    assert_eq!(lane.stored().await.requested_effort.as_deref(), Some("old"));
    let record = lane.read().await.unwrap();
    let expected = ProviderSessionResumeInputs {
        requested_mode: Some("plan".into()),
        requested_model: Some(OTHER.into()),
        requested_effort: Some("low".into()),
        ..Default::default()
    };
    assert_eq!(record.resume, expected);
    lane.recover().await;
    lane.activate(record).await;
    assert_eq!(lane.stored().await, expected);
    lane.save(SessionStoreWrite::SaveMode("ask".into()), false)
        .await;
    assert_eq!(
        lane.stored().await,
        ProviderSessionResumeInputs {
            requested_mode: Some("ask".into()),
            ..expected
        }
    );
    lane.close().await;
}

#[tokio::test]
async fn the_next_entry_saves_each_choice_and_a_new_model_supersedes_both_pending_values() {
    let mut lane = Lane::open().await;
    for write in [
        SessionStoreWrite::SaveMode("plan".into()),
        SessionStoreWrite::SaveChoice(Model(NEON.into())),
        SessionStoreWrite::SaveChoice(Effort("low".into())),
    ] {
        lane.fault(FAIL_ALL).await;
        lane.save(write, true).await;
        lane.recover().await;
        lane.read().await.unwrap();
    }
    assert_eq!(
        lane.stored().await,
        ProviderSessionResumeInputs {
            requested_mode: Some("plan".into()),
            requested_model: Some(NEON.into()),
            requested_effort: Some("low".into()),
            ..Default::default()
        }
    );
    lane.fault(FAIL_MODEL).await;
    lane.save(SessionStoreWrite::SaveChoice(Model("stale".into())), true)
        .await;
    lane.save(SessionStoreWrite::SaveChoice(Effort("high".into())), true)
        .await;
    lane.recover().await;
    lane.save(SessionStoreWrite::SaveChoice(Model(OTHER.into())), false)
        .await;
    lane.read().await.unwrap();
    let saved = lane.stored().await;
    assert_eq!(saved.requested_model.as_deref(), Some(OTHER));
    assert_eq!(saved.requested_effort, None);
    lane.close().await;
}

#[tokio::test]
async fn closing_saves_the_latest_mode_without_another_entry() {
    let mut lane = Lane::open().await;
    lane.fault(FAIL_MODE).await;
    for mode in ["ask", "plan"] {
        lane.save(SessionStoreWrite::SaveMode(mode.into()), true)
            .await;
    }
    lane.recover().await;
    let target = lane.target.clone();
    let book = lane.book.clone();
    let fixture = lane.close().await;
    book.finish_saves(
        &SharedSessionStore::new(fixture.store.clone()),
        fixture.clock.as_ref(),
        &CancellationToken::new(),
    )
    .await;
    let saved = fixture
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.resume.requested_mode.as_deref(), Some("plan"));
}

#[tokio::test]
async fn a_missing_record_ends_the_retry_with_one_warning() {
    use tracing_subscriber::prelude::*;
    #[derive(Clone, Default)]
    struct Warnings(Arc<std::sync::atomic::AtomicUsize>);
    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Warnings {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if event.metadata().name() == "session_choice_retry_refused"
                && *event.metadata().level() == tracing::Level::WARN
            {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    let warnings = Warnings::default();
    let _guard =
        tracing::subscriber::set_default(tracing_subscriber::registry().with(warnings.clone()));
    let mut lane = Lane::open().await;
    lane.fault(FAIL_MODE).await;
    lane.save(SessionStoreWrite::SaveMode("lost".into()), true)
        .await;
    lane.recover().await;
    sqlx::query("DELETE FROM provider_session_records")
        .execute(&mut lane.db)
        .await
        .unwrap();
    assert!(lane.read().await.is_none());
    assert!(lane.read().await.is_none());
    lane.fixture.record_session("choices").await;
    assert_eq!(
        lane.read().await.unwrap().resume.requested_mode.as_deref(),
        Some("original")
    );
    lane.close().await;
    assert_eq!(warnings.0.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_definitive_model_refusal_releases_the_newer_effort_for_its_own_save() {
    let mut lane = Lane::open().await;
    lane.fault(FAIL_MODEL).await;
    lane.save(SessionStoreWrite::SaveChoice(Model(OTHER.into())), true)
        .await;
    lane.save(SessionStoreWrite::SaveChoice(Effort("high".into())), true)
        .await;
    assert_eq!(lane.stored().await.requested_effort, None);
    lane.recover().await;
    lane.fault(
        "CREATE TRIGGER fail_choice BEFORE UPDATE OF requested_model
        ON provider_session_records BEGIN SELECT RAISE(IGNORE); END",
    )
    .await;
    lane.read().await.unwrap();
    let saved = lane.stored().await;
    assert_eq!(saved.requested_model, None);
    assert_eq!(saved.requested_effort.as_deref(), Some("high"));
    lane.recover().await;
    lane.read().await.unwrap();
    assert_eq!(lane.stored().await, saved);
    lane.close().await;
}

#[hegel::test(test_cases = 24)]
fn recovery_preserves_the_last_choices_across_generated_lane_histories(case: hegel::TestCase) {
    let steps: Vec<_> = (0..case.draw(gs::integers::<u8>().min_value(6).max_value(20)))
        .map(|_| {
            (
                case.draw(gs::booleans()),
                case.draw(gs::integers::<u8>().max_value(4)),
            )
        })
        .collect();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(run_choice_history(steps));
}

async fn run_choice_history(steps: Vec<(bool, u8)>) {
    let mut lane = Lane::open().await;
    let mut expected = ProviderSessionResumeInputs {
        requested_mode: Some("original".into()),
        ..Default::default()
    };
    let (other, runner) = lane.other_door();
    let other_task = tokio::spawn(runner.run(lane.stop.clone()));
    let mut other = other;
    for (index, (failed, action)) in steps.into_iter().enumerate() {
        std::mem::swap(&mut other, &mut lane.lane);
        let value = format!("choice-{index}");
        if failed {
            lane.fault(FAIL_ALL).await;
        }
        let write = match action {
            0 => {
                expected.requested_mode = Some(value.clone());
                SessionStoreWrite::SaveMode(value)
            }
            1 => {
                expected.requested_model = Some(value.clone());
                expected.requested_effort = None;
                SessionStoreWrite::SaveChoice(Model(value))
            }
            2 => {
                expected.requested_effort = Some(value.clone());
                SessionStoreWrite::SaveChoice(Effort(value))
            }
            _ => {
                let setup = lane.read().await.unwrap();
                assert_eq!(setup.resume, expected);
                if failed {
                    lane.recover().await;
                }
                if action == 4 {
                    lane.activate(setup).await;
                }
                continue;
            }
        };
        lane.save(write, failed).await;
        if failed {
            lane.recover().await;
        }
    }
    assert_eq!(lane.read().await.unwrap().resume, expected);
    assert_eq!(lane.stored().await, expected);
    lane.close().await;
    other_task.await.unwrap();
}

#[tokio::test]
async fn a_replacement_sees_pending_choices_and_older_work_cannot_erase_its_effort() {
    for queued in [true, false] {
        let mut lane = Lane::open().await;
        let (old, runner) = lane.other_door();
        let stop = CancellationToken::new();
        let ticket = old
            .offer(
                lane.owner,
                SessionStoreWrite::SaveChoice(Model(NEON.into())),
            )
            .unwrap();
        let task;
        if !queued {
            lane.fault(FAIL_MODEL).await;
            task = tokio::spawn(runner.run(stop.clone()));
            assert!(matches!(
                ticket.settlement().await,
                Err(SessionStoreWaitError::Store(
                    SessionStoreError::CommitOutcomeUnknown
                ))
            ));
            assert_eq!(
                lane.read().await.unwrap().resume.requested_model.as_deref(),
                Some(NEON)
            );
            lane.recover().await;
            lane.save(SessionStoreWrite::SaveChoice(Model(OTHER.into())), false)
                .await;
            lane.save(SessionStoreWrite::SaveChoice(Effort("high".into())), false)
                .await;
        } else {
            lane.save(SessionStoreWrite::SaveChoice(Model(OTHER.into())), false)
                .await;
            lane.save(SessionStoreWrite::SaveChoice(Effort("high".into())), false)
                .await;
            task = tokio::spawn(runner.run(stop.clone()));
            assert!(matches!(
                ticket.settlement().await,
                Ok(SessionStoreSettlement::ChoiceSaved)
            ));
        }
        stop.cancel();
        task.await.unwrap();
        let saved = lane.stored().await;
        assert_eq!(saved.requested_model.as_deref(), Some(OTHER));
        assert_eq!(saved.requested_effort.as_deref(), Some("high"));
        lane.close().await;
    }
}

#[derive(Clone, Default)]
struct StopWarnings(Arc<std::sync::Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for StopWarnings {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if event.metadata().target() == "session_access"
            && *event.metadata().level() == tracing::Level::WARN
        {
            let mut line = String::new();
            event.record(
                &mut |key: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                    use std::fmt::Write as _;
                    write!(line, "{}={value:?} ", key.name()).unwrap();
                },
            );
            self.0.lock().unwrap().push(line);
        }
    }
}

impl StopWarnings {
    fn capture(&self) -> tracing::subscriber::DefaultGuard {
        use tracing_subscriber::prelude::*;
        tracing::subscriber::set_default(tracing_subscriber::registry().with(self.clone()))
    }

    fn assert_lost(&self, kind: &str) {
        let lines = self.0.lock().unwrap();
        let lost: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("second stop"))
            .collect();
        assert_eq!(lost.len(), 1, "{lines:?}");
        assert!(
            lost[0].contains("choices") && lost[0].contains(kind),
            "{lines:?}"
        );
    }
}

#[tokio::test]
async fn host_stop_retries_on_the_injected_clock_and_a_second_stop_interrupts_the_pause() {
    use router_clock::RuntimeClock as _;
    for abandon in [false, true] {
        let warnings = StopWarnings::default();
        let _capture = warnings.capture();
        let mut lane = Lane::open().await;
        lane.fault(FAIL_MODE).await;
        lane.save(SessionStoreWrite::SaveMode("plan".into()), true)
            .await;
        let stop = CancellationToken::new();
        let clock = lane.fixture.clock.clone();
        let book = lane.book.clone();
        let store = SharedSessionStore::new(lane.fixture.store.clone());
        let deadline = clock.monotonic_now().after(Duration::from_secs(1));
        let finish = book.finish_saves(&store, clock.as_ref(), &stop);
        tokio::pin!(finish);
        tokio::select! {
            ()=clock.not_due_check_now(deadline)=>{},
            ()=&mut finish=>panic!("stop left before the first retry"),
        }
        if abandon {
            clock.advance(Duration::from_secs(10)).unwrap();
            let retry = clock.monotonic_now().after(Duration::from_secs(2));
            tokio::select! {
                ()=clock.not_due_check_now(retry)=>{},
                ()=&mut finish=>panic!("stop did not keep retrying"),
            }
            assert!(
                warnings
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|line| line.contains("waits for unsaved choices")
                        && line.contains("choices"))
            );
        }
        lane.recover().await;
        if abandon {
            stop.cancel();
        } else {
            clock.advance(Duration::from_secs(1)).unwrap();
        }
        finish.await;
        if abandon {
            warnings.assert_lost("mode");
        }
        assert_eq!(
            lane.stored().await.requested_mode.as_deref(),
            Some(if abandon { "original" } else { "plan" })
        );
        lane.close().await;
    }
}

#[tokio::test]
async fn second_stop_counts_the_in_flight_sqlite_write_and_starts_no_other_write() {
    let warnings = StopWarnings::default();
    let _capture = warnings.capture();
    let mut lane = Lane::open().await;
    lane.fault(FAIL_ALL).await;
    lane.save(SessionStoreWrite::SaveChoice(Model(NEON.into())), true)
        .await;
    lane.save(SessionStoreWrite::SaveChoice(Effort("low".into())), true)
        .await;
    lane.recover().await;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut lane.db)
        .await
        .unwrap();
    let stop = CancellationToken::new();
    let book = lane.book.clone();
    let store = SharedSessionStore::new(lane.fixture.store.clone());
    let clock = lane.fixture.clock.clone();
    let finish = book.finish_saves(&store, clock.as_ref(), &stop);
    tokio::pin!(finish);
    assert!(futures_util::poll!(&mut finish).is_pending());
    assert!(lane.fixture.store.try_lock().is_err());
    stop.cancel();
    assert!(futures_util::poll!(&mut finish).is_pending());
    sqlx::query("COMMIT").execute(&mut lane.db).await.unwrap();
    finish.await;
    warnings.assert_lost("effort");
    let saved = lane.stored().await;
    assert_eq!(saved.requested_model.as_deref(), Some(NEON));
    assert_eq!(saved.requested_effort, None);
    lane.close().await;
}
