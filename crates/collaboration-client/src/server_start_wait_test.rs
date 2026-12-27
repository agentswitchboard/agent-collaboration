//! When a call on a session gives up, on the injected clock.
use super::*;
use router_clock::ManualClock;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Call {
    clock: ManualClock,
    starting: Arc<AtomicBool>,
    told: Arc<Mutex<Vec<String>>>,
}

impl Call {
    fn new(starting: bool) -> Self {
        Self {
            clock: ManualClock::new("2026-12-26T12:00:00Z".parse().expect("time")),
            starting: Arc::new(AtomicBool::new(starting)),
            told: Arc::default(),
        }
    }
    async fn wait<T>(&self, answer: impl Future<Output = T>) -> Result<T, Unanswered> {
        let told = self.told.clone();
        let report = move |text: &str| told.lock().expect("told").push(text.to_owned());
        let starting = self.starting.clone();
        let wait = answer_or_starting(&self.clock, answer, move || {
            Box::pin(std::future::ready(starting.load(Ordering::Relaxed)))
        });
        with_server_wait_reporter(report, wait).await
    }
    async fn next_look(&self, moved: Duration) {
        let look = self.clock.monotonic_now() + LOOK;
        self.clock.not_due_check_now(look).await;
        self.clock.advance(moved).expect("clock");
    }
}

/// It answers after a day. The caller was told once what it waits for.
#[tokio::test]
async fn a_starting_server_is_waited_for() {
    let call = Call::new(true);
    let (answer, answered) = tokio::sync::oneshot::channel::<u8>();
    let clock = async {
        for _ in 0..24 {
            call.next_look(Duration::from_secs(3600)).await;
        }
        answer.send(7).expect("still waiting");
    };
    let (waited, ()) = tokio::join!(call.wait(answered), clock);
    assert!(matches!(waited, Ok(Ok(7))));
    let told = call.told.lock().expect("told").clone();
    assert_eq!(told, [WAITING.to_owned()]);
}

/// As before: half a minute, also when the server came up and then hangs.
#[tokio::test]
async fn a_server_that_runs_and_never_answers_ends_the_call() {
    for starts_first in [false, true] {
        let call = Call::new(starts_first);
        let clock = async {
            if starts_first {
                call.next_look(LOOK).await;
                // The look after which it is no longer starting.
                call.clock
                    .not_due_check_now(call.clock.monotonic_now() + LOOK)
                    .await;
                call.starting.store(false, Ordering::Relaxed);
            }
            for _ in 0..6 {
                call.next_look(LOOK).await;
            }
        };
        let started = call.clock.monotonic_now();
        let (waited, ()) = tokio::join!(call.wait(std::future::pending::<()>()), clock);
        assert!(waited.is_err());
        let waited = call
            .clock
            .monotonic_now()
            .saturating_duration_since(started);
        let expected = ANSWER_LIMIT + if starts_first { LOOK } else { Duration::ZERO };
        assert_eq!(waited, expected);
        assert_eq!(
            call.told.lock().expect("told").len(),
            usize::from(starts_first)
        );
    }
}
