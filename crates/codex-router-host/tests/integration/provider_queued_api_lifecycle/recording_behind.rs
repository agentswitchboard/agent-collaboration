//! Prompts in a session's line while the Router cannot save session records: they keep their
//! place, `show` and `wait` say why, and a cancel or a close acts at once.
#![expect(
    clippy::expect_used,
    reason = "A Host or fixture that does not do its part must fail its test."
)]

use super::lifecycle_host::{
    HostRoot, LifecycleHost, SHORT_WAIT, cursor_reactive, human, private_root, prompt_texts,
    release, until_recorded,
};
use super::prompt_loads_session::cancel;
use super::{completed, not_sent_reason, texts};
use collaboration_client::ConversationOperationResult;
use collaboration_protocol::{
    ConversationOperationQueueState, ConversationOperationWaitOutput, OperationId,
    ProviderIdentity, ProviderOperationEffect, ProviderPromptStopReason, QueueWait, SessionRef,
};
use router_clock::{ClockNow as _, ManualClock};
use sqlx::{Connection as _, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{path::PathBuf, sync::Arc, time::Duration};

/// One step of the injected clock for each answer of the Host, so that its deadlines, which run
/// on that clock, never pass before the Host had a turn.
async fn pass_time(host: &LifecycleHost, clock: &ManualClock, step: Duration) {
    let _no_such_operation = host.show(&OperationId::generate()).await;
    clock.advance(step).expect("the injected clock goes on");
}

/// Lets time pass until `work` is done.
pub(super) async fn while_time_passes<T>(
    host: &LifecycleHost,
    clock: &ManualClock,
    step: Duration,
    work: impl Future<Output = T>,
) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = pass_time(host, clock, step) => {}
        }
    }
}

struct Behind {
    host: LifecycleHost,
    clock: Arc<ManualClock>,
    owner: ProviderIdentity,
    target: SessionRef,
    receipt: PathBuf,
    /// The three prompts in the line of a session whose turn has ended.
    waiting: Vec<OperationId>,
    texts: Vec<String>,
    log_lock: SqliteConnection,
}

/// Three prompts wait behind a turn. Another program takes the lock of the session log, the
/// Router notices, and only then the turn ends.
async fn three_prompts_while_the_log_is_locked(staging: &std::path::Path) -> Behind {
    let receipt = staging.join("wire.json");
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let host = LifecycleHost::start_on_clock(
        HostRoot::Owned(private_root()),
        cursor_reactive(&receipt, &["hold-first-prompt-open", "advertise-close"]),
        super::lifecycle_host::CURSOR_ENDPOINT,
        Some(clock.clone()),
    )
    .await;
    let owner = human("recording-owner");
    let target = host.create(&owner).await;
    let other = host.create(&owner).await;
    let _held = host.spawn_prompt(
        &target,
        &owner,
        OperationId::generate(),
        "first",
        SHORT_WAIT,
    );
    until_recorded(&receipt, "session/prompt", 1).await;
    let texts = texts("queued", 3);
    let waiting = while_time_passes(
        &host,
        &clock,
        Duration::from_millis(50),
        host.queue_in_order(&target, &owner, &texts),
    )
    .await;

    let log = host
        .root
        .path()
        .join(switchboard_session_events::SESSION_LOG_FILE_NAME);
    let mut log_lock = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(log)
            .busy_timeout(Duration::from_secs(10)),
    )
    .await
    .expect("a second connection to the log");
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut log_lock)
        .await
        .expect("lock the log");
    // The owner's rule D41: a new prompt to an idle session is refused, with the reason.
    let refusal = loop {
        let probe = host.spawn_prompt(&other, &owner, OperationId::generate(), "probe", SHORT_WAIT);
        while !probe.is_finished() {
            pass_time(&host, &clock, Duration::from_millis(50)).await;
        }
        // Until the first save has failed a prompt can be taken, or find the Router busy.
        if let Err(refused) = probe.await.expect("probe task") {
            let refused = format!("{refused:?}");
            if refused.contains("cannot save session records")
                && (refused.contains("file is busy")
                    || refused.contains("a save is taking too long"))
            {
                break refused;
            }
        }
        pass_time(&host, &clock, Duration::from_millis(50)).await;
    };
    assert!(
        refusal.contains("Send the prompt again when saving has caught up"),
        "{refusal}"
    );
    release(&receipt);
    Behind {
        host,
        clock,
        owner,
        target,
        receipt,
        waiting,
        texts,
        log_lock,
    }
}

impl Behind {
    async fn wait_for_close(&self, close: &OperationId) {
        // A save that already reported Busy needs its recovery probe after unlock.
        // Only advance registered short waits, never the 30 s close deadline.
        let clock = &self.clock;
        let drive_recovery = async {
            let interval = switchboard_session_events::BUSY_RECOVERY_PROBE_INTERVAL;
            let limit = clock.monotonic_now().after(SHORT_WAIT);
            while clock.monotonic_now() < limit {
                let now = clock.monotonic_now();
                if let Some(wait) = clock.active_waits().into_iter().find(|wait| {
                    wait.deadline > now
                        && wait.deadline <= now.after(interval)
                        && wait.deadline <= limit
                }) {
                    clock
                        .advance(wait.deadline.saturating_duration_since(now))
                        .expect("recovery probe");
                    clock.wait_until_dropped(wait.id).await;
                } else {
                    tokio::task::yield_now().await;
                }
            }
        };
        let closed = self.host.wait(close);
        tokio::pin!(closed);
        tokio::select! {
            result = &mut closed => result,
            () = drive_recovery => closed.await,
        }
        .expect("the session is closed");
    }

    async fn until_shown_waiting(&self, prompt: &OperationId) -> QueueWait {
        loop {
            let shown = self
                .host
                .show(prompt)
                .await
                .expect("the prompt is on record");
            if let Some(ConversationOperationQueueState::RouterQueued {
                waiting: Some(waiting),
            }) = shown.queue_state
            {
                return waiting;
            }
            tokio::task::yield_now().await;
        }
    }

    fn sent(&self) -> Vec<String> {
        let mut sent = prompt_texts(&self.receipt);
        sent.retain(|text| text != "probe");
        sent
    }

    async fn unlock(&mut self) {
        sqlx::query("ROLLBACK")
            .execute(&mut self.log_lock)
            .await
            .expect("unlock the log");
    }

    async fn while_time_passes<T>(&self, step: Duration, work: impl Future<Output = T>) -> T {
        while_time_passes(&self.host, &self.clock, step, work).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompts_in_the_line_wait_until_saving_has_caught_up_and_say_why() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let mut behind = three_prompts_while_the_log_is_locked(staging.path()).await;
    let waiting = behind.waiting.clone();
    let [first, second, third] = waiting.as_slice() else {
        panic!("three prompts were queued")
    };

    for prompt in [first, second, third] {
        let waiting = behind.until_shown_waiting(prompt).await;
        // A save that still waits for the lock takes too long; one that gave up found it busy.
        let names_the_cause = ["file is busy", "a save is taking too long"]
            .iter()
            .any(|cause| waiting.reason.contains(cause));
        assert!(
            names_the_cause
                && waiting.reason.contains("keeps its place")
                && waiting.since.is_some(),
            "{waiting:?}"
        );
    }
    assert!(cancel(&behind.host, &behind.target, &behind.owner, second).await);
    assert_eq!(
        not_sent_reason(&behind.host.wait(second).await),
        Some((
            "not sent: cancelled from the queue".to_owned(),
            ProviderOperationEffect::None
        ))
    );

    // Whoever waits hears after 60 s that it still waits, long before its own time is over.
    let began = behind.clock.monotonic_now();
    let still = behind
        .while_time_passes(
            Duration::from_secs(1),
            behind.host.wait_once(third, 24 * 60 * 60),
        )
        .await
        .expect("an answer to the wait");
    let waited = behind
        .clock
        .monotonic_now()
        .saturating_duration_since(began);
    assert!(matches!(
        still.output,
        ConversationOperationWaitOutput::Pending
    ));
    assert!(
        matches!(
            still.operation.queue_state,
            Some(ConversationOperationQueueState::RouterQueued { waiting: Some(_) })
        ),
        "{still:?}"
    );
    assert!(
        (Duration::from_secs(60)..Duration::from_secs(24 * 60 * 60)).contains(&waited),
        "{waited:?}"
    );
    assert_eq!(
        behind.sent(),
        ["first"],
        "nothing is sent while it is behind"
    );

    behind.unlock().await;
    for prompt in [first, third] {
        let end = behind
            .while_time_passes(Duration::from_millis(50), behind.host.wait(prompt))
            .await;
        assert_eq!(
            completed(&end),
            Some(ProviderPromptStopReason::EndTurn),
            "{end:?}"
        );
    }
    assert_eq!(
        behind.sent(),
        ["first", behind.texts[0].as_str(), behind.texts[2].as_str()]
    );
    let (_root, stopped) = behind.host.stop().await;
    stopped.expect("Host shutdown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_ends_the_prompts_that_wait_for_the_log() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let mut behind = three_prompts_while_the_log_is_locked(staging.path()).await;
    let _waits = behind.until_shown_waiting(&behind.waiting[0]).await;

    let close = OperationId::generate();
    behind
        .host
        .close(&behind.target, &behind.owner, close.clone())
        .await
        .expect("close admitted");
    for prompt in &behind.waiting {
        assert_eq!(
            not_sent_reason(&behind.host.wait(prompt).await),
            Some((
                "not sent: session closed".to_owned(),
                ProviderOperationEffect::None
            ))
        );
    }
    behind.unlock().await;
    behind.wait_for_close(&close).await;
    assert_eq!(behind.sent(), ["first"]);
    let (_root, stopped) = behind.host.stop().await;
    stopped.expect("Host shutdown");
}

/// A caller of `prompt` gets the same reason, in the text that every program shows.
#[test]
fn the_answer_of_a_queued_prompt_names_the_reason() {
    let target: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {
            "serviceId": "019f0000-0000-7000-8000-000000000001",
            "endpointId": "cursor-local"
        },
        "sessionId": "session"
    }))
    .expect("session reference");
    let waiting = QueueWait {
        reason: "The Router cannot save session records right now.".to_owned(),
        since: None,
    };
    let ConversationOperationResult::Queued { follow_up, .. } =
        ConversationOperationResult::queued(OperationId::generate(), target, Some(&waiting))
    else {
        panic!("a queued prompt")
    };
    assert!(follow_up.contains(&waiting.reason) && !follow_up.contains("is in a turn"));
}

/// A start that could not pause a session's earlier prompts lets no turn begin there until the
/// next start. No later save can help, so whoever waits is told at once, not after 60 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_held_until_the_next_start_keeps_the_prompt_and_tells_the_caller_at_once() {
    let staging = tempfile::tempdir().expect("receipt folder");
    let owner = human("held-owner");
    let host =
        LifecycleHost::start(cursor_reactive(&staging.path().join("before.json"), &[])).await;
    let target = host.create(&owner).await;
    let before = OperationId::generate();
    let _answer = host
        .prompt(&target, &owner, before.clone(), "before", SHORT_WAIT)
        .await;
    assert!(completed(&host.wait(&before).await).is_some());
    let (root, stopped) = host.stop().await;
    stopped.expect("first Host shutdown");
    let mut log = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(
            root.path()
                .join(switchboard_session_events::SESSION_LOG_FILE_NAME),
        ),
    )
    .await
    .expect("the stopped Host's log");
    for damage in [
        "INSERT INTO session_waiting_prompts (waiting_row_id, session_log_id, request_id, \
           queue_order, entry_version, paused, queued_event_id, created_at, updated_at) \
         SELECT '019f0000-0000-7000-8000-000000000001', headers.session_log_id, \
           '019f0000-0000-7000-8000-000000000002', 1, 1, 0, events.event_id, 1, 1 \
         FROM session_headers AS headers \
         JOIN session_events AS events ON events.history_id = headers.current_history_id \
         LIMIT 1",
        "CREATE TRIGGER refuse_pause BEFORE UPDATE ON session_waiting_prompts \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    ] {
        sqlx::query(damage)
            .execute(&mut log)
            .await
            .expect("an earlier prompt that cannot be paused");
    }
    log.close().await.expect("close the log");
    let receipt = staging.path().join("wire.json");
    let host = LifecycleHost::start_in(root, cursor_reactive(&receipt, &[])).await;

    // The caller would wait an hour, far beyond this test's own limit.
    let held = OperationId::generate();
    let told = host
        .queue(
            &target,
            &owner,
            held.clone(),
            "held",
            Duration::from_secs(3_600),
        )
        .await;
    let shown = host.show(&held).await.expect("the prompt is on record");
    // A prompt that names no delivery comes after it, and its caller hears the same.
    let behind = OperationId::generate();
    let told_behind = host
        .prompt(
            &target,
            &owner,
            behind.clone(),
            "behind",
            Duration::from_secs(3_600),
        )
        .await;
    let shown_behind = host.show(&behind).await.expect("the prompt is on record");
    let cancelled = cancel(&host, &target, &owner, &held).await
        && cancel(&host, &target, &owner, &behind).await;
    let end = host.wait(&held).await;
    let sent = prompt_texts(&receipt);
    let (_root, stopped) = host.stop().await;

    for (told, shown) in [(told, shown), (told_behind, shown_behind)] {
        let Ok(ConversationOperationResult::Queued { follow_up, .. }) = told else {
            panic!("the prompt keeps waiting: {told:?}")
        };
        assert!(follow_up.contains("damaged"), "{follow_up}");
        assert!(
            matches!(
                &shown.queue_state,
                Some(ConversationOperationQueueState::RouterQueued { waiting: Some(waiting) })
                    if waiting.reason.contains("damaged") && waiting.since.is_none()
            ),
            "{shown:?}"
        );
    }
    assert!(cancelled);
    assert_eq!(
        not_sent_reason(&end),
        Some((
            "not sent: cancelled from the queue".to_owned(),
            ProviderOperationEffect::None
        ))
    );
    assert_eq!(sent, Vec::<String>::new());
    stopped.expect("Host shutdown");
}
