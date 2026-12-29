use super::{Action, Failure, Questions, Refusal, Reply, SIDE_QUESTION_TIMEOUT, UNKNOWN};
use crate::{
    external_provider_supervisor::{ConnectionShutdown, HarnessConnection, PromptRefusal},
    session_owner_lifecycle_reports::SessionHarnessProvider,
    session_owner_scripted_harness_test_support::{ReplayCapture, ScriptedHarness},
};
use collaboration_protocol::{OperationId, SessionRef};
use futures_util::FutureExt as _;
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use router_clock::ManualClock;
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use switchboard_session_store::{ProviderOperationStore, SharedSessionStore};
use switchboard_session_store_contracts::SessionStore;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use workspace_ids::RequestId;

fn parent() -> SessionRef {
    serde_json::from_value(serde_json::json!({
        "endpoint":{"serviceId":"019f0000-0000-7000-8000-000000000024","endpointId":"claude-local"},
        "sessionId":"parent"
    }))
    .unwrap()
}

fn request(n: u32) -> RequestId {
    format!("019f0000-0000-7000-8000-{n:012}").parse().unwrap()
}

#[tokio::test]
async fn independent_questions_join_duplicates_refuse_a_third_and_keep_settled_answers() {
    let registry = Questions::default();
    let tasks = TaskTracker::new();
    let session = parent();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let release = CancellationToken::new();
    let count = Arc::new(AtomicUsize::new(0));
    let call = |n: u32, action| {
        let start = release.clone();
        let count = count.clone();
        let id = request(n);
        registry.handle(
            &tasks,
            clock.clone(),
            (session.clone(), id),
            action,
            move |text, cancel, _| async move {
                count.fetch_add(1, Ordering::SeqCst);
                tokio::select! {
                 biased;
                 ()=cancel.cancelled()=>Reply::Failed{reason:Failure::Cancelled},
                 ()=start.cancelled()=>Reply::Answered{text}
                }
            },
        )
    };
    let ask = |n| call(n, Action::Ask(format!("answer {n}")));
    assert_eq!(call(1, Action::Status).await, UNKNOWN);
    assert_eq!(call(1, Action::Cancel).await, UNKNOWN);
    let while_running = async {
        assert_eq!(call(1, Action::Status).await, Reply::Running);
        assert_eq!(
            ask(3).await,
            Reply::Refused {
                reason: Refusal::Busy
            }
        );
        release.cancel();
    };
    let (a, b, repeat, ()) = tokio::join!(biased; ask(1), ask(2), ask(1), while_running);
    assert_eq!(
        a,
        Reply::Answered {
            text: "answer 1".into()
        }
    );
    assert_eq!(
        b,
        Reply::Answered {
            text: "answer 2".into()
        }
    );
    assert_eq!(repeat, a);
    assert_eq!(ask(1).await, a);
    assert_eq!(call(1, Action::Cancel).await, a);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let (answer, cancelled) = tokio::join!(biased; ask(4), call(4, Action::Cancel));
    assert_eq!(
        answer,
        Reply::Failed {
            reason: Failure::Cancelled
        }
    );
    assert_eq!(cancelled, answer);
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn stalled_operations_lose_their_slots_on_cancel_and_at_the_admission_deadline() {
    let registry = Questions::default();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let tasks = TaskTracker::new();
    let call = |n, action| {
        registry.handle(
            &tasks,
            clock.clone(),
            (parent(), request(n)),
            action,
            |text, _, _| async move {
                if text == "next" {
                    Reply::Answered { text }
                } else {
                    std::future::pending().await
                }
            },
        )
    };
    let next = |n| call(n, Action::Ask("next".into()));
    let mut fork = Box::pin(call(1, Action::Ask("fork".into())));
    let mut delete = Box::pin(call(2, Action::Ask("delete".into())));
    assert!(fork.as_mut().now_or_never().is_none());
    assert!(delete.as_mut().now_or_never().is_none());
    assert_eq!(
        next(3).await,
        Reply::Refused {
            reason: Refusal::Busy
        }
    );
    assert_eq!(
        call(1, Action::Cancel).await,
        Reply::Failed {
            reason: Failure::Cancelled
        }
    );
    assert_eq!(
        fork.await,
        Reply::Failed {
            reason: Failure::Cancelled
        }
    );
    assert_eq!(
        next(3).await,
        Reply::Answered {
            text: "next".into()
        }
    );
    let mut held = Box::pin(call(4, Action::Ask("held".into())));
    clock.advance(std::time::Duration::from_secs(59)).unwrap();
    assert!(held.as_mut().now_or_never().is_none());
    assert_eq!(
        next(5).await,
        Reply::Refused {
            reason: Refusal::Busy
        }
    );
    clock
        .advance(SIDE_QUESTION_TIMEOUT - std::time::Duration::from_secs(59))
        .unwrap();
    assert_eq!(
        delete.await,
        Reply::Failed {
            reason: Failure::TimedOut
        }
    );
    assert_eq!(call(4, Action::Status).await, Reply::Running);
    assert_eq!(
        next(5).await,
        Reply::Answered {
            text: "next".into()
        }
    );
    assert_eq!(call(4, Action::Cancel).await, held.await);
    tasks.close();
    tasks.wait().await;
}

#[derive(Default)]
struct RecoveryConnection {
    attempts: std::sync::Mutex<Vec<String>>,
}

impl HarnessConnection for RecoveryConnection {
    fn delete_ephemeral_fork(&self, id: String) -> RequestFuture<'_, bool> {
        Box::pin(async move {
            let confirmed = id == "removed";
            self.attempts.lock().unwrap().push(id);
            confirmed
        })
    }

    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider> {
        ScriptedHarness::new(tasks, ReplayCapture::Complete).0
    }
    fn capabilities(&self, _: Option<CapabilityReport>) -> RequestFuture<'_, CapabilityReport> {
        panic!("recovery must not load a session")
    }
    fn prepare_prompt(
        &self,
        _: ProviderTurnInput,
        _: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>> {
        Box::pin(async { Err(PromptRefusal::Unclassified) })
    }
    fn take_permission_refusal(
        &self,
        _: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason> {
        None
    }
    fn reuses_setting_confirmation(&self, _: ProviderSettingKind) -> bool {
        false
    }
    fn ended_on_oversized_message(&self) -> bool {
        false
    }
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown> {
        Box::pin(async { ConnectionShutdown::Stopped })
    }
}

#[tokio::test]
async fn startup_retries_orphans_and_clears_only_confirmed_deletions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("operations.sqlite");
    let endpoint = parent().endpoint;
    {
        let mut old_store = ProviderOperationStore::open(&path).await.unwrap();
        for (n, child) in [(1, "removed"), (2, "retry")] {
            old_store
                .record_ephemeral_fork(&endpoint, child, request(n).as_str(), i64::from(n))
                .await
                .unwrap();
        }
    }
    let reopened = ProviderOperationStore::open(&path).await.unwrap();
    let store = Arc::new(SharedSessionStore::new(Arc::new(tokio::sync::Mutex::new(
        reopened,
    ))));
    let questions = Questions::default();
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (record, clear) =
        questions.custody_hooks(store.clone(), clock, endpoint.clone(), request(3));
    assert!(record("live".into()).await);
    let connection = RecoveryConnection::default();

    questions
        .drain_pending(store.as_ref(), &endpoint, &connection)
        .await;

    let mut attempts = connection.attempts.into_inner().unwrap();
    attempts.sort();
    assert_eq!(attempts, ["removed", "retry"]);
    assert_eq!(
        store
            .lock()
            .await
            .pending_ephemeral_forks(&endpoint)
            .await
            .unwrap(),
        ["live", "retry"]
    );
    assert!(clear("live".into()).await);
    assert_eq!(
        store
            .lock()
            .await
            .pending_ephemeral_forks(&endpoint)
            .await
            .unwrap(),
        ["retry"]
    );
}
