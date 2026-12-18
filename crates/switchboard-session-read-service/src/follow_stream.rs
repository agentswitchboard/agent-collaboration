//! Follow (R38, R54, R37, R39, M20): every saved event after the reader's place, then each
//! open part's whole text once, then live events and coalesced text, until the stream ends.
//!
//! The join is one atomic cut from the writer: saved events up to its head are read back from
//! the log, and everything after it arrives on the live stream, so nothing is skipped or sent
//! twice. Every frame, replayed or live, is released through the revocation gate under the
//! authority the follow was admitted with; a revoked follow ends refused at once, even while
//! idle.

use std::collections::VecDeque;
use std::sync::Arc;

use router_clock::{ClockInstant, RuntimeClock};
use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FrameOrdinal, SessionPosition,
    StartAgainReason, UnavailableReason,
};
use switchboard_session_events::{
    LivePartKind, LiveTextAddition, OpenPartText, SessionLiveChange, SessionLiveCut,
    SessionLogWriter,
};
use switchboard_session_log::{
    PlaceWindow, SessionLogEventPayload, SessionLogEventRecord, SessionLogHistoryId,
};
use switchboard_session_payloads::{BoundedText, ItemId};
use switchboard_session_ports::FollowFrames;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::{CancellationToken, DropGuard};
use workspace_ids::{HistoryId, SessionReadAddress};

use crate::follow_queue::{FollowQueue, FrameBody, StreamEnding};
use crate::live_text_batcher::LiveTextBatcher;
use crate::read_limits::ReadLimits;
pub(crate) use crate::receipt_frames::ReceiptDetail;
use crate::receipt_frames::published_record;
use crate::revocation_gate::{ReleaseFence, RevocationGate};
use crate::text_bounds::bounded_tail;

#[path = "follow_stream_guarded.rs"]
mod guarded;

/// Where an admitted follow starts, already checked against the join.
pub(crate) enum FollowFrom {
    /// Every saved event after this number.
    After(u64),
    /// The latest body of every item as of this number, then every saved event after it.
    Baseline(u64),
}

/// What an admitted follow runs with.
pub(crate) struct AdmittedFollow {
    pub(crate) writer: Arc<SessionLogWriter>,
    pub(crate) gate: Arc<RevocationGate>,
    pub(crate) clock: Arc<dyn RuntimeClock>,
    pub(crate) fence: ReleaseFence,
    pub(crate) address: SessionReadAddress,
    pub(crate) wire_history: HistoryId,
    pub(crate) cut: SessionLiveCut,
    pub(crate) from: FollowFrom,
    pub(crate) max_bytes: usize,
    pub(crate) limits: ReadLimits,
    /// Whether this follower may drive the session, decided at admission (R71, R80).
    pub(crate) receipt_detail: ReceiptDetail,
}

/// The authority a follow was admitted under: every frame, its end frame included, is
/// released only while it holds.
pub(crate) struct FollowRelease {
    pub(crate) gate: Arc<RevocationGate>,
    pub(crate) fence: ReleaseFence,
}

struct FollowRun {
    writer: Arc<SessionLogWriter>,
    history_id: SessionLogHistoryId,
    wire_history: HistoryId,
    staged: VecDeque<FrameBody>,
    replay_after: u64,
    replay_through: u64,
    replay_batch: u32,
    open_texts: Option<Vec<FrameBody>>,
    live: Arc<FollowQueue>,
    receipt_detail: ReceiptDetail,
    _pump: DropGuard,
}

/// One follow call's frames, numbered from 1, the last always an end frame.
pub struct ReadFollow {
    address: SessionReadAddress,
    /// `None` only for a follow that ended before its caller was authorized.
    release: Option<FollowRelease>,
    run: Option<Box<FollowRun>>,
    /// The ending of a follow refused or ended before it started.
    pending_end: Option<StreamEnding>,
    next_ordinal: Option<FrameOrdinal>,
    last_offered: Option<SessionPosition>,
}

impl ReadFollow {
    /// A follow that ends at once. An ending after authorization carries the authority it is
    /// released under.
    pub(crate) fn ended(
        address: SessionReadAddress,
        ending: StreamEnding,
        release: Option<FollowRelease>,
    ) -> Self {
        Self {
            address,
            release,
            run: None,
            pending_end: Some(ending),
            next_ordinal: Some(FrameOrdinal::FIRST),
            last_offered: None,
        }
    }

    /// Starts an admitted follow: its live pump runs from the join on.
    pub(crate) fn start(admitted: AdmittedFollow) -> Self {
        let AdmittedFollow {
            writer,
            gate,
            clock,
            fence,
            address,
            wire_history,
            cut,
            from,
            max_bytes,
            limits,
            receipt_detail,
        } = admitted;
        let SessionLiveCut {
            history_id,
            durable_head,
            open_parts,
            changes,
        } = cut;
        let live = Arc::new(FollowQueue::new(max_bytes));
        let stop = CancellationToken::new();
        let pump = LivePump {
            queue: Arc::clone(&live),
            gate: Arc::clone(&gate),
            fence: fence.clone(),
            clock,
            wire_history: wire_history.clone(),
            batcher: LiveTextBatcher::after_join(
                &open_parts,
                limits.text_batch_interval,
                limits.tool_output_cap_bytes,
            ),
            last_saved: durable_head,
            receipt_detail,
        };
        tokio::spawn(pump.run(changes, stop.clone()));
        let mut staged = VecDeque::new();
        let replay_after = match from {
            FollowFrom::After(after) => after,
            FollowFrom::Baseline(as_of) => {
                // Its items are read when the frame is reached.
                staged.push_back(FrameBody::Baseline {
                    history_id: wire_history.clone(),
                    as_of,
                    items: Vec::new(),
                });
                as_of
            }
        };
        let open_texts = open_parts
            .iter()
            .map(|part| open_text(part, limits.tool_output_cap_bytes))
            .collect();
        let run = FollowRun {
            writer,
            history_id,
            wire_history,
            staged,
            replay_after,
            replay_through: durable_head,
            replay_batch: limits.replay_batch_events.max(1),
            open_texts: Some(open_texts),
            live,
            receipt_detail,
            _pump: stop.drop_guard(),
        };
        Self {
            address,
            release: Some(FollowRelease { gate, fence }),
            run: Some(Box::new(run)),
            pending_end: None,
            next_ordinal: Some(FrameOrdinal::FIRST),
            last_offered: None,
        }
    }

    fn ordinal(&mut self) -> Option<FrameOrdinal> {
        let ordinal = self.next_ordinal?;
        self.next_ordinal = ordinal.checked_next().ok();
        Some(ordinal)
    }

    fn end_frame(&mut self, ending: StreamEnding) -> Option<FollowFrame> {
        self.run = None;
        self.pending_end = None;
        let ordinal = self.ordinal()?;
        // Nothing follows an end frame.
        self.next_ordinal = None;
        let end = match ending {
            StreamEnding::Refused => FollowEnd::Refused,
            StreamEnding::StartAgain(reason) => {
                self.ended_with(AuthorizedSessionEnding::StartAgain {
                    address: self.address.clone(),
                    reason,
                })
            }
            StreamEnding::Unavailable(reason) => {
                self.ended_with(AuthorizedSessionEnding::Unavailable {
                    address: self.address.clone(),
                    reason,
                })
            }
            StreamEnding::CancelledOrTimedOut => {
                self.ended_with(AuthorizedSessionEnding::CancelledOrTimedOut {
                    address: self.address.clone(),
                })
            }
        };
        Some(FollowFrame::End { ordinal, end })
    }

    fn ended_with(&self, ending: AuthorizedSessionEnding) -> FollowEnd {
        FollowEnd::Ended {
            ending,
            last_position: self.last_offered.clone(),
        }
    }

    /// An end frame is released like any other: once the follow's authority advanced, the
    /// follow ends refused, whatever it was about to say.
    async fn released_end(&mut self, ending: StreamEnding) -> Option<FollowFrame> {
        // A refusal has no protected contents. Do not enqueue a second
        // authorization read while an idle follow is being fenced.
        if matches!(ending, StreamEnding::Refused) {
            return self.end_frame(ending);
        }
        let ending = match &self.release {
            Some(release) if release.gate.release(&release.fence, ()).await.is_err() => {
                StreamEnding::Refused
            }
            _ => ending,
        };
        self.end_frame(ending)
    }

    async fn next(&mut self) -> Option<FollowFrame> {
        if let Some(ending) = self.pending_end.take() {
            return self.released_end(ending).await;
        }
        let run = self.run.as_mut()?;
        let body = run.next_body().await;
        let body = match body {
            FrameBody::End(ending) => return self.released_end(ending).await,
            body => body,
        };
        let released = match &self.release {
            Some(release) => release.gate.release(&release.fence, body).await.ok(),
            // A running follow was always admitted; without an authority nothing is released.
            None => None,
        };
        let Some(body) = released else {
            return self.end_frame(StreamEnding::Refused);
        };
        if self
            .next_ordinal
            .is_some_and(|ordinal| ordinal.checked_next().is_err())
        {
            // The last ordinal is kept for the end frame.
            return self.end_frame(StreamEnding::CancelledOrTimedOut);
        }
        let ordinal = self.ordinal()?;
        Some(match body {
            FrameBody::Event {
                history_id,
                event,
                record,
            } => {
                let position = SessionPosition::SavedHistory {
                    history_id,
                    event: event.into(),
                };
                self.last_offered = Some(position.clone());
                FollowFrame::Event {
                    ordinal,
                    position,
                    record,
                }
            }
            FrameBody::Baseline {
                history_id,
                as_of,
                items,
            } => FollowFrame::Baseline {
                ordinal,
                history_id,
                as_of: as_of.into(),
                items,
            },
            FrameBody::OpenText {
                item_id,
                part_id,
                part_revision,
                text,
            } => FollowFrame::OpenText {
                ordinal,
                item_id,
                part_id,
                part_revision,
                text,
            },
            FrameBody::TextAddition {
                item_id,
                part_id,
                part_revision,
                from_byte,
                text,
            } => FollowFrame::TextAddition {
                ordinal,
                item_id,
                part_id,
                part_revision,
                from_byte,
                text,
            },
            FrameBody::End(_) => return None,
        })
    }
}

impl FollowFrames for ReadFollow {
    fn next_frame(&mut self) -> impl Future<Output = Option<FollowFrame>> + Send {
        Box::pin(self.next())
    }
}

impl FollowRun {
    async fn next_body(&mut self) -> FrameBody {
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
        match self
            .writer
            .items_as_of(
                &self.history_id,
                as_of,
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

/// The frame of a saved event a reader is sent: only an event that carries an item has a
/// published wire form; the log's own turn and wait events advance the position silently.
/// The item a saved event ends or replaces: its finish, interruption or correction.
fn item_ended_or_replaced(payload: &SessionLogEventPayload) -> Option<&ItemId> {
    match payload {
        SessionLogEventPayload::ItemFinished { item }
        | SessionLogEventPayload::ItemInterrupted { item }
        | SessionLogEventPayload::ItemCorrected { item } => Some(&item.id),
        SessionLogEventPayload::ItemOpened { .. }
        | SessionLogEventPayload::ApprovalWaitOpened { .. }
        | SessionLogEventPayload::ApprovalWaitClosed { .. }
        | SessionLogEventPayload::TurnStarted { .. }
        | SessionLogEventPayload::TurnEnded { .. }
        | SessionLogEventPayload::TurnInterrupted { .. }
        | SessionLogEventPayload::Refilled { .. }
        | SessionLogEventPayload::Command { .. }
        | SessionLogEventPayload::TitleChanged { .. }
        | SessionLogEventPayload::Forked { .. } => None,
    }
}

fn event_frame(
    history_id: &HistoryId,
    event_number: u64,
    record: &SessionLogEventRecord,
    detail: ReceiptDetail,
) -> Option<FrameBody> {
    Some(FrameBody::Event {
        history_id: history_id.clone(),
        event: event_number,
        record: published_record(&record.request_id, &record.payload, detail)?,
    })
}

/// An open part's whole text so far; a running tool's output keeps its newest window, marked
/// cut with its full size (D22).
fn open_text(part: &OpenPartText, tool_output_cap: usize) -> FrameBody {
    let text = match part.kind {
        LivePartKind::ToolOutput => bounded_tail(&part.text, tool_output_cap),
        LivePartKind::Text => BoundedText::whole(part.text.clone()),
    };
    FrameBody::OpenText {
        item_id: part.item_id.clone(),
        part_id: part.part_id.clone(),
        part_revision: part.part_revision,
        text,
    }
}

/// Sleeps on the injected clock until `deadline`, or never when there is none.
async fn sleep_until_if(clock: Arc<dyn RuntimeClock>, deadline: Option<ClockInstant>) {
    match deadline {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Moves one session's live stream into one follower's queue, coalescing text.
struct LivePump {
    queue: Arc<FollowQueue>,
    gate: Arc<RevocationGate>,
    fence: ReleaseFence,
    clock: Arc<dyn RuntimeClock>,
    wire_history: HistoryId,
    batcher: LiveTextBatcher,
    last_saved: u64,
    receipt_detail: ReceiptDetail,
}

impl LivePump {
    async fn run(
        mut self,
        mut changes: tokio::sync::broadcast::Receiver<SessionLiveChange>,
        stop: CancellationToken,
    ) {
        // Subscribed first, then checked: an advance after the follow was admitted and before
        // this subscription is caught here, and any later one wakes the select below.
        let mut bindings = match &self.fence.session {
            Some(session) => session.directory.binding_changes().await,
            None => None,
        };
        let mut advances = self.gate.advances();
        if !self.gate.holds(&self.fence) || self.fence.hold_session().await.is_err() {
            self.end(StreamEnding::Refused);
            return;
        }
        loop {
            let send_due = sleep_until_if(Arc::clone(&self.clock), self.batcher.next_send());
            // Re-armed each turn from the clock's reading, so a corrected wall clock moves it.
            let expires_at = self.gate.ticket_expiry_deadline(&self.fence);
            let expired = sleep_until_if(Arc::clone(&self.clock), expires_at);
            let keep_going = tokio::select! {
                biased;
                () = stop.cancelled() => false,
                changed = advances.changed() => match changed {
                    Ok(()) if self.gate.holds(&self.fence) => true,
                    // Revoked: an idle follow ends at once, not at its next frame.
                    Ok(()) => self.end(StreamEnding::Refused),
                    Err(_) => false,
                },
                // The ticket expired on the injected clock: an idle follow ends then too.
                () = expired => self.gate.holds(&self.fence) || self.end(StreamEnding::Refused),
                changed = async {
                    let Some((registrations, credentials)) = &mut bindings else {
                        return std::future::pending().await;
                    };
                    tokio::select! {
                        result = registrations.changed() => result,
                        result = credentials.changed() => result,
                    }
                } => {
                    if changed.is_err() || self.fence.hold_session().await.is_err() {
                        self.end(StreamEnding::Refused)
                    } else {
                        true
                    }
                },
                () = send_due => self.send_batch(),
                change = changes.recv() => self.apply(change),
            };
            if !keep_going {
                return;
            }
        }
    }

    /// The send deadline came: everything waiting goes.
    fn send_batch(&mut self) -> bool {
        let batch = self.batcher.take_batch();
        self.send(batch)
    }

    /// One item's saved event or close is next: only that item's waiting text goes first.
    /// Every other open part keeps its cadence.
    fn send_item(&mut self, item_id: &ItemId) -> bool {
        let batch = self.batcher.take_item(item_id);
        self.send(batch)
    }

    fn send(&self, batch: Vec<LiveTextAddition>) -> bool {
        batch.into_iter().all(|addition| {
            self.queue.push(FrameBody::TextAddition {
                item_id: addition.item_id,
                part_id: addition.part_id,
                part_revision: addition.part_revision,
                from_byte: addition.from_byte,
                text: addition.text,
            })
        })
    }

    fn apply(&mut self, change: Result<SessionLiveChange, RecvError>) -> bool {
        match change {
            Ok(SessionLiveChange::Saved(event)) => {
                if event.event_number <= self.last_saved {
                    return true;
                }
                // Text told before an item's finish, interruption or correction reaches the
                // reader before that event. Other records naming the item, such as its approval
                // waits, leave the item open and its text on the send deadline.
                if let Some(item_id) = item_ended_or_replaced(&event.record.payload)
                    && !self.send_item(&item_id.clone())
                {
                    return false;
                }
                if event.event_number != self.last_saved + 1 {
                    return self.end(StreamEnding::CancelledOrTimedOut);
                }
                self.last_saved = event.event_number;
                match event_frame(
                    &self.wire_history,
                    event.event_number,
                    &event.record,
                    self.receipt_detail,
                ) {
                    Some(frame) => self.queue.push(frame),
                    None => true,
                }
            }
            Ok(SessionLiveChange::PartRevision {
                item_id,
                part_id,
                kind,
                part_revision,
            }) => {
                self.batcher
                    .begin_revision(&item_id, &part_id, kind, part_revision);
                true
            }
            Ok(SessionLiveChange::TextAdded(addition)) => {
                self.batcher.add(&addition, self.clock.monotonic_now());
                true
            }
            Ok(SessionLiveChange::PartClosed { item_id, part_id }) => {
                let sent = self.send_item(&item_id);
                self.batcher.close(&item_id, &part_id);
                sent
            }
            Ok(SessionLiveChange::HistoryReplaced { .. }) => {
                self.end(StreamEnding::StartAgain(StartAgainReason::HistoryReplaced))
            }
            // The reader fell behind the live stream itself: cut off, never waited for.
            Err(RecvError::Lagged(_)) => self.end(StreamEnding::CancelledOrTimedOut),
            Err(RecvError::Closed) => self.end(StreamEnding::Unavailable(
                UnavailableReason::StoreUnavailable,
            )),
        }
    }

    fn end(&self, ending: StreamEnding) -> bool {
        self.queue.push(FrameBody::End(ending));
        false
    }
}
