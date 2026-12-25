//! A real lane and a second SQLite connection that controls which updates can land.
use super::*;
use crate::session_store_lane::{
    SessionStoreLane, SessionStoreSettlement, SessionStoreWaitError, SessionStoreWrite,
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
        let (lane, runner) = SessionStoreLane::new(
            owner,
            target.clone(),
            Arc::new(SharedSessionStore::new(fixture.store.clone())),
            fixture.clock.clone(),
        );
        let stop = CancellationToken::new();
        let task = tokio::spawn(runner.run(stop.clone()));
        Self {
            fixture,
            target,
            db,
            owner,
            lane,
            stop,
            task,
        }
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
    let fixture = lane.close().await;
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
    for (index, (failed, action)) in steps.into_iter().enumerate() {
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
}
