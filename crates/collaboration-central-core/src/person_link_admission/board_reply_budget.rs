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
/// follow them. A single item that cannot fit alone is a Central fault.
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
    let empty_frame = frame_len::<Rpc>(correlation, target, build(Vec::new(), true))?;
    let budget = LINK_MAX_EGRESS_TEXT_BYTES
        .checked_sub(empty_frame + PAGE_EXTRAS_RESERVE_BYTES)
        .ok_or(StoreFailure::Unavailable)?;
    let mut used = 0_usize;
    let mut kept = 0_usize;
    for item in &items {
        let item_bytes = serde_json::to_vec(item)
            .map_err(|_| StoreFailure::Unavailable)?
            .len()
            + 1;
        if used + item_bytes > budget {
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
        if items.pop().is_none() {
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
