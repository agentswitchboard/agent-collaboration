//! Fit one Board page into one Person link reply frame. A thread's posts may
//! hold 64 KiB each, so a full page can pass the link's egress limit; the page
//! then carries the longest prefix that fits and continues after its last item.
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LINK_MAX_EGRESS_TEXT_BYTES,
    LinkFrame, TypedCallResult, encode_text,
};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use serde::Serialize;

/// Room kept for what a page carries beside its items: the actors a post page
/// describes and the continuation cursor.
const PAGE_EXTRAS_RESERVE_BYTES: usize = 64 * 1024;

/// The page `build` makes from the longest prefix of `items` whose whole reply
/// frame fits the link. `build` receives the kept items and whether more
/// follow them. No stored items make an empty page. A page never drops every
/// stored item: when the first one cannot fit alone, that is a Central fault,
/// not an empty page that ends the walk.
pub(super) fn fit_page<Rpc, Item>(
    correlation: &CorrelationId,
    target: &OrganizationId,
    items: Vec<Item>,
    more_fetched: bool,
    build: impl Fn(Vec<Item>, bool) -> Rpc::Reply,
) -> Result<Rpc::Reply, StoreFailure>
where
    Rpc: CentralLinkRpc<Target = OrganizationId>,
    Rpc::Reply: Clone,
    Item: Serialize + Clone,
{
    if items.is_empty() {
        return Ok(build(items, more_fetched));
    }
    // The reserve only estimates the prefix to try; the encoded frame decides,
    // so the first item is always tried against the link's real limit.
    let empty_frame = frame_len::<Rpc>(correlation, target, build(Vec::new(), true))?;
    let estimate =
        LINK_MAX_EGRESS_TEXT_BYTES.saturating_sub(empty_frame + PAGE_EXTRAS_RESERVE_BYTES);
    let mut used = 0_usize;
    let mut kept = 0_usize;
    for item in &items {
        let item_bytes = serde_json::to_vec(item)
            .map_err(|_| StoreFailure::Unavailable)?
            .len()
            + 1;
        if kept > 0 && used + item_bytes > estimate {
            break;
        }
        used += item_bytes;
        kept += 1;
    }
    let mut items = items;
    let mut more = more_fetched || kept < items.len();
    items.truncate(kept);
    loop {
        let page = build(items.clone(), more);
        if frame_len::<Rpc>(correlation, target, page.clone())? <= LINK_MAX_EGRESS_TEXT_BYTES {
            return Ok(page);
        }
        items.pop();
        if items.is_empty() {
            return Err(StoreFailure::Unavailable);
        }
        more = true;
    }
}

fn frame_len<Rpc>(
    correlation: &CorrelationId,
    target: &OrganizationId,
    page: Rpc::Reply,
) -> Result<usize, StoreFailure>
where
    Rpc: CentralLinkRpc<Target = OrganizationId>,
{
    let frame = LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id: correlation.clone(),
        result: Box::new(TypedCallResult::Answered {
            reply: Rpc::reply(Envelope {
                target: target.clone(),
                body: page,
            }),
        }),
    });
    encode_text(&frame, FrameDirection::ToRouter)
        .map(|text| text.len())
        .map_err(|_| StoreFailure::Unavailable)
}

#[cfg(test)]
#[path = "board_reply_budget_test.rs"]
mod tests;
