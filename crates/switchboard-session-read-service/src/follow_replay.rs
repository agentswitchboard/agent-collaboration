//! Replay the durable prefix before draining the live queue captured at the join.
use super::{FollowRun, FrameBody, StreamEnding, event_frame};
use switchboard_session_calls::{StartAgainReason, UnavailableReason};
use switchboard_session_log::{ItemCut, PlaceWindow};

impl FollowRun {
    pub(super) async fn next_body(&mut self) -> FrameBody {
        loop {
            if let Some(body) = self.staged.pop_front() {
                return match body {
                    FrameBody::Baseline { as_of, .. } => self.baseline(as_of).await,
                    body => body,
                };
            }
            if self.replay_after < self.replay_through {
                if let Err(ending) = self.replay_step().await {
                    return FrameBody::End(ending);
                }
                continue;
            }
            if let Some(open_texts) = self.open_texts.take() {
                self.staged.extend(open_texts);
                continue;
            }
            return self.live.pop().await;
        }
    }

    async fn baseline(&mut self, as_of: u64) -> FrameBody {
        let cut = if as_of == self.replay_through {
            ItemCut {
                event_number: as_of,
                last_item_place: self.last_item_place,
            }
        } else {
            let Ok(cut) = self.writer.baseline_item_cut(&self.history_id, as_of).await else {
                return FrameBody::End(StreamEnding::Unavailable(
                    UnavailableReason::StoreUnavailable,
                ));
            };
            cut
        };
        match self
            .writer
            .items_as_of(
                &self.history_id,
                cut,
                PlaceWindow::Newer {
                    after: 0,
                    limit: u32::MAX,
                },
            )
            .await
        {
            Ok(items) => FrameBody::Baseline {
                history_id: self.wire_history.clone(),
                as_of,
                items: items.into_iter().map(|read| read.item).collect(),
            },
            Err(_) => FrameBody::End(StreamEnding::Unavailable(
                UnavailableReason::StoreUnavailable,
            )),
        }
    }

    async fn replay_step(&mut self) -> Result<(), StreamEnding> {
        let room = self.replay_through - self.replay_after;
        let limit = self
            .replay_batch
            .min(u32::try_from(room).unwrap_or(u32::MAX));
        let events = self
            .writer
            .events_after(&self.history_id, self.replay_after, limit)
            .await
            .map_err(|_| StreamEnding::Unavailable(UnavailableReason::StoreUnavailable))?;
        if events.is_empty() {
            // The history the join named no longer has these events.
            return Err(StreamEnding::StartAgain(StartAgainReason::HistoryReplaced));
        }
        for event in events {
            if event.event_number > self.replay_through {
                break;
            }
            self.replay_after = event.event_number;
            if let Some(body) = event_frame(
                &self.wire_history,
                event.event_number,
                &event.record,
                self.receipt_detail,
            ) {
                self.staged.push_back(body);
            }
        }
        Ok(())
    }
}
