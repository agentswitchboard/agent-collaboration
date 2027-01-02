//! Page progress and remote-workspace retries shared by both machine-link hosts.
use crate::workspace_collaboration_checkpoints::MailAdmissionFailure;
use central_storage::StoreFailure;
use fleet_contracts::mail_link::{
    MAX_REMOTE_WORKSPACE_RETRY_ITEMS, REMOTE_WORKSPACE_RETRY_BACKOFF_MS, WELCOME_PAGE_SIZE,
    WelcomeRawCursor, WelcomeScanPage, WelcomeScannedDelivery,
};
use workspace_ids::MessageId;

#[derive(Default)]
pub(crate) struct WelcomeScan {
    pub page: WelcomeScanPage,
}

impl WelcomeScan {
    pub fn accepts_body(
        direct_only: bool,
        body: &workspace_model::central_mail::MessageBody,
    ) -> bool {
        !direct_only
            || matches!(
                body,
                workspace_model::central_mail::MessageBody::Direct { .. }
            )
    }

    pub fn admit(
        &mut self,
        entry: WelcomeScannedDelivery,
        decision: Result<bool, MailAdmissionFailure>,
        last: bool,
    ) -> Result<bool, StoreFailure> {
        let page = &mut self.page;
        match decision {
            Ok(true) => page.deliveries.push(entry.delivery),
            Ok(false) => {}
            Err(MailAdmissionFailure::Corrupt(reason)) => {
                tracing::warn!(?reason, message = "skipping corrupt mail admission");
                page.skipped_corrupt += 1;
            }
            Err(MailAdmissionFailure::RemoteWorkspaceUnavailable) => {
                tracing::warn!(message = "remote mail source unavailable");
                if page.remote_unavailable_ids.len() < MAX_REMOTE_WORKSPACE_RETRY_ITEMS {
                    page.remote_unavailable_ids
                        .push(entry.delivery.message.message_id);
                } else {
                    page.remote_unavailable_overflow_cursor
                        .get_or_insert_with(|| page.next_cursor.clone());
                }
            }
            Err(MailAdmissionFailure::CentralUnavailable(error)) => {
                if page.deliveries.is_empty() {
                    return Err(error);
                }
                return Ok(true);
            }
        }
        page.next_cursor = Some(entry.cursor);
        if page.deliveries.len() == WELCOME_PAGE_SIZE {
            if last {
                page.next_cursor = None;
                page.exhausted = true;
            }
            return Ok(true);
        }
        Ok(false)
    }
}

/// A single retry queue belongs to the physical socket, including across hibernation.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteRetries {
    #[serde(rename = "i", default, skip_serializing_if = "Vec::is_empty")]
    pub remote_retry_items: Vec<(MessageId, u8)>,
    #[serde(rename = "o", default, skip_serializing_if = "Option::is_none")]
    pub remote_retry_overflow: Option<(Option<WelcomeRawCursor>, u8)>,
    #[serde(rename = "n", default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<i64>,
}

impl RemoteRetries {
    pub fn is_empty(&self) -> bool {
        !self.has_remote_retries() && self.next_retry_at_ms.is_none()
    }

    pub fn is_retry_due(&self, now_ms: i64) -> bool {
        self.has_remote_retries() && self.next_retry_at_ms.is_none_or(|due| now_ms >= due)
    }

    fn arm(&mut self, budget: u8, now_ms: i64) {
        let [first, second, last] = REMOTE_WORKSPACE_RETRY_BACKOFF_MS;
        let delay = match budget {
            0 => return,
            1 => last,
            2 => second,
            _ => first,
        };
        // A fresh failure must not bring an existing socket deadline forward.
        self.next_retry_at_ms
            .get_or_insert(now_ms.saturating_add(delay));
    }

    pub fn has_remote_retries(&self) -> bool {
        !self.remote_retry_items.is_empty() || self.remote_retry_overflow.is_some()
    }

    pub fn record_remote_retry(
        &mut self,
        id: MessageId,
        fallback: Option<WelcomeRawCursor>,
        budget: u8,
        now_ms: i64,
    ) {
        if budget == 0 || self.remote_retry_items.iter().any(|(key, _)| key == &id) {
            return;
        }
        if self.remote_retry_items.len() < MAX_REMOTE_WORKSPACE_RETRY_ITEMS {
            self.arm(budget, now_ms);
            self.remote_retry_items.push((id, budget));
        } else {
            self.record_remote_overflow(fallback, budget, now_ms);
        }
    }

    fn record_remote_overflow(
        &mut self,
        cursor: Option<WelcomeRawCursor>,
        budget: u8,
        now_ms: i64,
    ) {
        if budget == 0 {
            return;
        }
        self.arm(budget, now_ms);
        if let Some((start, remaining)) = &mut self.remote_retry_overflow {
            if cursor < *start {
                *start = cursor;
            }
            *remaining = (*remaining).min(budget);
        } else {
            self.remote_retry_overflow = Some((cursor, budget));
        }
    }

    pub fn record_scan(
        &mut self,
        page: &WelcomeScanPage,
        start: Option<&WelcomeRawCursor>,
        budget: Option<u8>,
        now_ms: i64,
    ) {
        let Some(budget) = budget else { return };
        for id in &page.remote_unavailable_ids {
            self.record_remote_retry(id.clone(), start.cloned(), budget, now_ms);
        }
        if let Some(cursor) = &page.remote_unavailable_overflow_cursor {
            self.record_remote_overflow(cursor.clone(), budget, now_ms);
        }
    }

    pub fn finish_attempt(&mut self, id: &MessageId, unavailable: bool, now_ms: i64) {
        let mut remaining = 0;
        self.remote_retry_items.retain_mut(|(key, attempts)| {
            if key != id {
                return true;
            }
            *attempts = attempts.saturating_sub(1);
            if unavailable {
                remaining = *attempts;
            }
            remaining > 0
        });
        self.arm(remaining, now_ms);
    }

    pub fn take_overflow(&mut self) -> Option<(Option<WelcomeRawCursor>, Option<u8>)> {
        let (cursor, attempts) = self.remote_retry_overflow.take()?;
        let remaining = attempts.saturating_sub(1);
        Some((cursor, (remaining > 0).then_some(remaining)))
    }
}

#[cfg(test)]
#[path = "welcome_scan_policy_test.rs"]
mod tests;
