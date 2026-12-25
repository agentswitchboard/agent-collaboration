use crate::{OnboardingMethod, valid_handoff_authorization_uri};
use std::time::Duration;

/// Only file contention is retried. The caller owns cancellation and time.
pub async fn retry_profile_lock<T, E, F: Future<Output = Result<T, E>>, S: Future<Output = ()>>(
    mut attempt: impl FnMut() -> F,
    busy: impl Fn(&E) -> bool,
    waiting: impl Fn(),
    sleep: impl Fn(Duration) -> S,
) -> Result<T, E> {
    let mut delay = Duration::from_millis(100);
    loop {
        match attempt().await {
            Err(error) if busy(&error) => {
                waiting();
                sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(1));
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
