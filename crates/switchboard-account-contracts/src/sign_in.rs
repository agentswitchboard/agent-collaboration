use crate::{OnboardingMethod, valid_handoff_authorization_uri};
use std::time::Duration;

/// Retry only contention. The caller supplies both time samples and sleeps.
pub async fn retry_profile_lock<T, E, F: Future<Output = Result<T, E>>, S: Future<Output = ()>>(
    started_at_ms: i64,
    mut attempt: impl FnMut() -> F,
    busy: impl Fn(&E) -> bool,
    now: impl Fn() -> i64,
    sleep: impl Fn(Duration) -> S,
) -> Result<T, E> {
    let deadline = started_at_ms.saturating_add(10_000);
    loop {
        match attempt().await {
            Err(error) if busy(&error) => {
                let remaining = deadline.saturating_sub(now());
                if remaining <= 0 {
                    return Err(error);
                }
                sleep(Duration::from_millis(remaining.unsigned_abs().min(100))).await;
                if now() >= deadline {
                    return Err(error);
                }
            }
            result => return result,
        }
    }
}

/// One tokenizer per output stream. Keep a partial token until whitespace arrives.
#[derive(Default)]
pub struct BrowserLoginOutput(zeroize::Zeroizing<Vec<u8>>);
impl BrowserLoginOutput {
    pub fn push(&mut self, chunk: &[u8], endpoint: &str) -> Option<String> {
        for &byte in chunk {
            if byte.is_ascii_whitespace() {
                let matched = std::str::from_utf8(&self.0)
                    .ok()
                    .filter(|raw| {
                        raw.split('?').next() == Some(endpoint)
                            && valid_handoff_authorization_uri(
                                OnboardingMethod::BrowserCodePaste,
                                Some(raw),
                            )
                    })
                    .map(str::to_owned);
                self.0.clear();
                if matched.is_some() {
                    return matched;
                }
            } else if self.0.len() <= 4096 {
                self.0.push(byte);
            }
        }
        None
    }
}
