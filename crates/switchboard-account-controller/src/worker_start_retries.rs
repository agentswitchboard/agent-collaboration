//! When a worker that would not start is started again, and when to stop trying (D205).
use std::{fmt::Display, time::Duration};

/// Four pauses (1, 2, 4, 8 s) give a passing fault 15 seconds plus the starts
/// themselves, while bounding the number of failures a waiting caller sees.
const START_ATTEMPTS: u32 = 5;

/// How long the program of a worker that just stopped stays stopped.
pub const PAUSE_AFTER_EXIT: Duration = Duration::from_secs(1);

/// Why one attempt brought no worker.
#[derive(Debug)]
pub enum StartAttemptError<E> {
    /// Another attempt would end the same way, so there is none.
    Refused(E),
    /// The program's own reason. It may start the next time.
    Failed(String),
}

impl<E> StartAttemptError<E> {
    pub fn map_refusal<T>(self, map: impl FnOnce(E) -> T) -> StartAttemptError<T> {
        match self {
            Self::Refused(error) => StartAttemptError::Refused(map(error)),
            Self::Failed(reason) => StartAttemptError::Failed(reason),
        }
    }
}

/// Attempt a start until it succeeds, is refused, or failed five times in a row.
/// `Failed` then holds the last reason. A slow attempt is not a failed one: nothing
/// here limits how long it takes. `pause` ends with an error to stop trying.
///
/// Every attempt that brought no worker is logged with its reason, under the name `program`.
pub async fn start_with_retries<T, E: Display, A, P>(
    program: impl Display,
    mut attempt: impl FnMut() -> A,
    pause: impl Fn(Duration) -> P,
) -> Result<T, StartAttemptError<E>>
where
    A: Future<Output = Result<T, StartAttemptError<E>>>,
    P: Future<Output = Result<(), E>>,
{
    let mut failed = 0;
    loop {
        match attempt().await {
            Err(StartAttemptError::Failed(reason)) => {
                failed += 1;
                tracing::warn!(%program, attempt = failed, %reason, "a program did not start");
                if failed == START_ATTEMPTS {
                    return Err(StartAttemptError::Failed(reason));
                }
                pause(Duration::from_secs(1 << (failed - 1)))
                    .await
                    .map_err(StartAttemptError::Refused)?;
            }
            Err(StartAttemptError::Refused(refusal)) => {
                tracing::warn!(%program, attempt = failed + 1, reason = %refusal, "a program was not started");
                return Err(StartAttemptError::Refused(refusal));
            }
            Ok(started) => return Ok(started),
        }
    }
}

#[cfg(test)]
#[path = "worker_start_retries_test.rs"]
mod tests;
