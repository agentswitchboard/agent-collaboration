use super::*;
use futures_util::FutureExt;

#[tokio::test]
async fn ninth_notice_goes_first_when_one_of_eight_finishes() {
    let slots = NoticeSlots::default();
    let mut active = Vec::new();
    for _ in 0..8 {
        active.push(slots.acquire().await);
    }
    let mut ninth = Box::pin(slots.acquire());
    let mut tenth = Box::pin(slots.acquire());
    assert!(ninth.as_mut().now_or_never().is_none());
    assert!(tenth.as_mut().now_or_never().is_none());
    drop(active.pop());
    assert!(tenth.as_mut().now_or_never().is_none());
    let ninth = ninth.as_mut().now_or_never().expect("first free slot");
    assert!(tenth.as_mut().now_or_never().is_none());
    drop(ninth);
    assert!(tenth.as_mut().now_or_never().is_some());
}
