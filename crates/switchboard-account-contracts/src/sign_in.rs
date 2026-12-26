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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitEnd {
    OneMinute,
    UntilFree,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct BusyAccounts {
    pub first: crate::ProfileLabel,
    pub others: Vec<crate::ProfileLabel>,
}
impl BusyAccounts {
    pub fn one(first: crate::ProfileLabel) -> Self {
        Self {
            first,
            others: Vec::new(),
        }
    }
}
impl std::fmt::Display for BusyAccounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, label) in std::iter::once(&self.first).chain(&self.others).enumerate() {
            if index != 0 {
                writeln!(f)?;
            }
            write!(
                f,
                "Account {:?} has been in use by another update on this Mac for over a minute. Nothing was started or sent. Try again, choose another account, or close the program that is updating it.",
                label.as_str()
            )?;
        }
        Ok(())
    }
}
