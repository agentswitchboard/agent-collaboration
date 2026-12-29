//! How long a call on a Codex session waits for its answer. The server of a managed account
//! may be starting for it, which takes as long as it takes. A server that runs and does not
//! answer ends the call as before.
use collaboration_protocol::{
    CodexSessionServer, CodexSessionServerPurpose, CodexSessionServerRequest, SessionId,
};
use futures_util::future::BoxFuture;
use router_clock::RuntimeClock;
use std::{sync::Arc, time::Duration};

/// How long a running server may take to answer.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// How often the call looks whether the server is starting.
const LOOK: Duration = Duration::from_secs(5);

const WAITING: &str = "waiting: the Codex server of this session's account is starting";

type Report = Arc<dyn Fn(&str) + Send + Sync>;

tokio::task_local! {
    static REPORT: Report;
}

/// Run `work`, and tell `report` when a call in it waits for a server to start.
pub async fn with_server_wait_reporter<F: Future>(
    report: impl Fn(&str) + Send + Sync + 'static,
    work: F,
) -> F::Output {
    REPORT.scope(Arc::new(report), work).await
}

/// The server ran, or was stopped, and nothing answered in time.
pub(crate) struct Unanswered;

/// Wait for `answer`. The limit counts only the time in which no server is starting.
/// Dropping this ends the wait at once.
pub(crate) async fn answer_or_starting<T>(
    clock: &dyn RuntimeClock,
    answer: impl Future<Output = T>,
    is_starting: impl Fn() -> BoxFuture<'static, bool> + Send,
) -> Result<T, Unanswered> {
    answer_with_limit(clock, ANSWER_LIMIT, answer, is_starting).await
}

pub(crate) async fn answer_with_limit<T>(
    clock: &dyn RuntimeClock,
    limit: Duration,
    answer: impl Future<Output = T>,
    is_starting: impl Fn() -> BoxFuture<'static, bool> + Send,
) -> Result<T, Unanswered> {
    let mut answer = std::pin::pin!(answer);
    let mut unanswered = Duration::ZERO;
    let mut told = false;
    while unanswered < limit {
        tokio::select! {
            biased;
            answer = &mut answer => return Ok(answer),
            () = clock.sleep_for(LOOK) => {}
        }
        let starting = tokio::select! {
            biased;
            answer = &mut answer => return Ok(answer),
            // A Router that does not say so within one look is not starting anything.
            starting = is_starting() => starting,
            () = clock.sleep_for(LOOK) => false,
        };
        if !starting {
            unanswered += LOOK;
            continue;
        }
        unanswered = Duration::ZERO;
        if !std::mem::replace(&mut told, true) {
            let _nobody_listens = REPORT.try_with(|report| report(WAITING));
        }
    }
    Err(Unanswered)
}

/// The question whether the session's server is starting, which `says_starting` reads.
pub(crate) fn asks_for(session_id: SessionId) -> CodexSessionServerRequest {
    CodexSessionServerRequest {
        session_id,
        purpose: CodexSessionServerPurpose::Observe,
    }
}

/// A Router that cannot say it is not starting anything.
pub(crate) fn says_starting(answer: &Result<CodexSessionServer, crate::ClientError>) -> bool {
    matches!(answer, Ok(CodexSessionServer::Starting))
}

#[cfg(test)]
#[path = "server_start_wait_test.rs"]
mod tests;
