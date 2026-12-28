//! Pages read as of one pinned event N (R52, R53).
//!
//! Show the saved body at the pin, never live text. Bound legacy oversized bodies before
//! fitting whole items to the page. A smaller caller budget gets the exact bytes needed
//! for the first item and its envelope. The cursor always uses the saved place.

use std::num::NonZeroU32;

use switchboard_session_calls::{
    HitMatch, PageBody, PageEdge, PageResponse, SearchHitRef, SessionCallResponse,
};
use switchboard_session_events::{SessionLogReadError, SessionLogWriter, item_within_limit};
use switchboard_session_log::{ItemAsOf, PlaceWindow};
use switchboard_session_payloads::ItemOrder;
use workspace_ids::{HistoryId, PinId, SessionReadAddress};

use crate::captured_position::CapturedPosition;

/// The pinned cut a page reads.
pub(crate) struct PageCut<'cut> {
    pub(crate) include_open_turn: bool,
    pub(crate) address: &'cut SessionReadAddress,
    pub(crate) position: &'cut CapturedPosition,
    pub(crate) pin_id: &'cut PinId,
    pub(crate) wire_history: &'cut HistoryId,
    pub(crate) limit: NonZeroU32,
    pub(crate) max_bytes: NonZeroU32,
}

/// A page, or the bytes needed for its envelope and first item (if present).
pub(crate) enum PageOutcome {
    Page(PageBody),
    TooLarge { needed_bytes: NonZeroU32 },
}

/// Which slice of the pinned cut to read.
#[derive(Clone, Copy)]
pub(crate) enum PageSlice {
    Newest,
    OlderThan(ItemOrder),
    NewerThan(ItemOrder),
}

fn page_item(row: ItemAsOf) -> ItemAsOf {
    ItemAsOf {
        item: item_within_limit(row.item),
        ..row
    }
}

impl PageCut<'_> {
    fn body(
        &self,
        items: &[ItemAsOf],
        older: PageEdge,
        newer: PageEdge,
        open_turn_id: Option<&switchboard_session_payloads::TurnId>,
    ) -> PageBody {
        PageBody {
            pin_id: self.pin_id.clone(),
            history_id: self.wire_history.clone(),
            as_of: self.position.cut.event_number.into(),
            open_turn_id: open_turn_id.cloned(),
            items: items.iter().map(|read| read.item.clone()).collect(),
            older,
            newer,
            hit: None,
        }
    }

    /// The encoded size of the whole reply carrying `body`.
    fn reply_bytes(&self, body: &PageBody) -> usize {
        let reply: PageResponse = SessionCallResponse::Ok {
            address: self.address.clone(),
            waiting_prompts: self.position.waiting.to_vec(),
            unreadable_waiting: self.position.unreadable_waiting,
            body: body.clone(),
        };
        serde_json::to_vec(&reply).map_or(usize::MAX, |encoded| encoded.len())
    }

    fn fits(&self, body: &PageBody) -> bool {
        self.reply_bytes(body) <= usize::try_from(self.max_bytes.get()).unwrap_or(usize::MAX)
    }

    fn too_large(&self, body: &PageBody) -> PageOutcome {
        let needed = u32::try_from(self.reply_bytes(body)).unwrap_or(u32::MAX);
        PageOutcome::TooLarge {
            needed_bytes: NonZeroU32::new(needed).unwrap_or(NonZeroU32::MAX),
        }
    }

    fn fetch_limit(&self) -> u32 {
        self.limit.get().saturating_add(1)
    }

    async fn any_beyond(
        &self,
        writer: &SessionLogWriter,
        window: PlaceWindow,
    ) -> Result<bool, SessionLogReadError> {
        Ok(!writer
            .items_as_of(&self.position.history_id, self.position.cut, window)
            .await?
            .is_empty())
    }

    /// Reads one slice. Items come back oldest first, each at a place after the last.
    pub(crate) async fn read(
        &self,
        writer: &SessionLogWriter,
        slice: PageSlice,
    ) -> Result<PageOutcome, SessionLogReadError> {
        let toward_older = !matches!(slice, PageSlice::NewerThan(_));
        let window = match slice {
            PageSlice::Newest => PlaceWindow::Older {
                before: None,
                limit: self.fetch_limit(),
            },
            PageSlice::OlderThan(before) => PlaceWindow::Older {
                before: Some(before.get()),
                limit: self.fetch_limit(),
            },
            PageSlice::NewerThan(after) => PlaceWindow::Newer {
                after: after.get(),
                limit: self.fetch_limit(),
            },
        };
        // Candidates in reading direction: newest first going older, oldest first going newer.
        let (items, open_turn_id) = writer
            .items_with_turn(
                &self.position.history_id,
                self.position.cut,
                window,
                self.include_open_turn,
            )
            .await?;
        let candidates = items.into_iter().map(page_item).collect::<Vec<_>>();
        if candidates.is_empty() {
            let empty = self.body(
                &[],
                PageEdge::Exhausted,
                PageEdge::Exhausted,
                open_turn_id.as_ref(),
            );
            return Ok(if self.fits(&empty) {
                PageOutcome::Page(empty)
            } else {
                self.too_large(&empty)
            });
        }
        let wanted = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let mut taken = candidates.len().min(wanted);
        loop {
            let mut items: Vec<ItemAsOf> = candidates.iter().take(taken).cloned().collect();
            if toward_older {
                items.reverse();
            }
            // `items` is now oldest first in both directions.
            let (oldest, newest) = (
                items.first().map(|read| read.place),
                items.last().map(|read| read.place),
            );
            let more_in_direction = taken < candidates.len();
            let (older, newer) = if toward_older {
                let older = edge(more_in_direction, oldest);
                let newer = match slice {
                    PageSlice::Newest => PageEdge::Exhausted,
                    _ => edge(
                        self.any_beyond(
                            writer,
                            PlaceWindow::Newer {
                                after: newest.unwrap_or(0),
                                limit: 1,
                            },
                        )
                        .await?,
                        newest,
                    ),
                };
                (older, newer)
            } else {
                let older = edge(
                    self.any_beyond(
                        writer,
                        PlaceWindow::Older {
                            before: oldest,
                            limit: 1,
                        },
                    )
                    .await?,
                    oldest,
                );
                (older, edge(more_in_direction, newest))
            };
            let body = self.body(&items, older, newer, open_turn_id.as_ref());
            if self.fits(&body) {
                return Ok(PageOutcome::Page(body));
            }
            if taken == 1 {
                return Ok(self.too_large(&body));
            }
            taken -= 1;
        }
    }

    /// The page around a search hit: the hit's item first, then its nearest older and newer
    /// neighbours in turn, as far as the limit and the byte budget allow. `None` when the hit's
    /// item is not in the pinned cut.
    pub(crate) async fn around(
        &self,
        writer: &SessionLogWriter,
        target: &SearchHitRef,
    ) -> Result<Option<PageOutcome>, SessionLogReadError> {
        let Some(hit) = writer
            .item_as_of(
                &self.position.history_id,
                target.item_id.as_str(),
                self.position.cut.event_number,
            )
            .await?
        else {
            return Ok(None);
        };
        let hit = page_item(hit);
        let hit_match = if hit.event_number == target.revision.get() {
            HitMatch::Unchanged
        } else {
            HitMatch::Changed
        };
        let limit = self.fetch_limit();
        let older = writer
            .items_as_of(
                &self.position.history_id,
                self.position.cut,
                PlaceWindow::Older {
                    before: Some(hit.place),
                    limit,
                },
            )
            .await?
            .into_iter()
            .map(page_item)
            .collect::<Vec<_>>();
        let newer = writer
            .items_as_of(
                &self.position.history_id,
                self.position.cut,
                PlaceWindow::Newer {
                    after: hit.place,
                    limit,
                },
            )
            .await?
            .into_iter()
            .map(page_item)
            .collect::<Vec<_>>();
        // The order items join the page in: the hit, then alternately older and newer.
        let hit_place = hit.place;
        let mut joining = vec![hit];
        for index in 0..older.len().max(newer.len()) {
            joining.extend(older.get(index).cloned());
            joining.extend(newer.get(index).cloned());
        }
        let wanted = usize::try_from(self.limit.get()).unwrap_or(usize::MAX);
        let mut taken = joining.len().min(wanted);
        loop {
            let mut items: Vec<ItemAsOf> = joining.iter().take(taken).cloned().collect();
            items.sort_by_key(|read| read.place);
            let older_taken = items.iter().filter(|read| read.place < hit_place).count();
            let newer_taken = taken - 1 - older_taken;
            let older_edge = edge(
                older_taken < older.len(),
                items.first().map(|read| read.place),
            );
            let newer_edge = edge(
                newer_taken < newer.len(),
                items.last().map(|read| read.place),
            );
            let mut body = self.body(&items, older_edge, newer_edge, None);
            body.hit = Some(hit_match);
            if self.fits(&body) {
                return Ok(Some(PageOutcome::Page(body)));
            }
            if taken == 1 {
                return Ok(Some(self.too_large(&body)));
            }
            taken -= 1;
        }
    }
}

fn edge(more: bool, from: Option<u64>) -> PageEdge {
    match (more, from) {
        (true, Some(from)) => PageEdge::More {
            from: ItemOrder::from(from),
        },
        _ => PageEdge::Exhausted,
    }
}
