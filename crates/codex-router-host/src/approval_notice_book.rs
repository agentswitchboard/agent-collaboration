//! Share a notice outcome across the three Host routes and managed queue drains.
use provider_session_machines::approval_notice_history::{
    NoticeHistory, NoticeResult, NoticeStart,
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery as Answer, ApprovalRequestId, CentralSessionId,
};
use tokio::sync::watch;

type Key = (CentralSessionId, ApprovalRequestId);

#[derive(Default)]
struct Entries {
    history: NoticeHistory<Key>,
    active: BTreeMap<Key, watch::Sender<Option<Answer>>>,
}

#[derive(Clone, Default)]
pub(crate) struct NoticeBook(Arc<Mutex<Entries>>);

pub(crate) struct Submission {
    book: NoticeBook,
    key: Key,
    on_drop: Option<Answer>,
}

impl NoticeBook {
    pub(crate) async fn claim(
        &self,
        session: &CentralSessionId,
        request: &ApprovalRequestId,
        clock: &dyn RuntimeClock,
    ) -> Result<Submission, Answer> {
        let key = (session.clone(), request.clone());
        let mut joined = {
            let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let elapsed = clock
                .monotonic_now()
                .saturating_duration_since(ClockInstant::ZERO);
            match entries.history.begin(key.clone(), elapsed) {
                NoticeStart::AlreadyHandled => return Err(Answer::Received),
                NoticeStart::Join => entries.active.get(&key).ok_or(Answer::Failed)?.subscribe(),
                NoticeStart::First | NoticeStart::Repeat => {
                    entries.active.insert(key.clone(), watch::channel(None).0);
                    return Ok(Submission {
                        book: self.clone(),
                        key,
                        on_drop: Some(Answer::Failed),
                    });
                }
            }
        };
        let answer = joined
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|value| *value);
        Err(answer.unwrap_or(Answer::NotKnown))
    }
}

impl Submission {
    pub(crate) fn submitting(&mut self) {
        self.on_drop = Some(Answer::NotKnown);
    }

    pub(crate) fn prevented(&mut self) {
        self.on_drop = Some(Answer::Failed);
    }

    pub(crate) fn finish(mut self, answer: Answer) -> Answer {
        self.complete(answer);
        answer
    }

    fn complete(&mut self, answer: Answer) {
        let outcome = match answer {
            Answer::Received => NoticeResult::Taken,
            Answer::NotKnown => NoticeResult::Unclear,
            Answer::Kept | Answer::NotHere | Answer::Failed => NoticeResult::DefiniteFailure,
        };
        let mut entries = self.book.0.lock().unwrap_or_else(PoisonError::into_inner);
        let spent = entries.history.settle(&self.key, outcome);
        if spent {
            tracing::warn!(request_id = %self.key.1, "second notice outcome unknown; unread approval remains listed");
        }
        if let Some(sender) = entries.active.remove(&self.key) {
            sender.send_replace(Some(answer));
        }
        self.on_drop = None;
    }
}

impl Drop for Submission {
    fn drop(&mut self) {
        if let Some(answer) = self.on_drop {
            self.complete(answer);
        }
    }
}
