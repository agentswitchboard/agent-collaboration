# Predictions before measurements

- INFERRED — With five background sessions deferred, three pages should keep ordinary reading responsive on the capped path. The byte burst of three 137 KB pages or three jump batches can still delay live text on the worse path. K bounds request count and says little about bytes.
- INFERRED — A shared 64 KiB applied-position limit should reduce the worst live delay under simultaneous demand. Its cost should show up as page-edge wait, especially for a large page over a long RTT. If the receiver only reports whole-page apply, a 137 KB page cannot finish under that limit.
- INFERRED — Independent response streams should cancel obsolete work sooner than an ordered lane that must drain out-of-date bytes. Resetting the whole ordered lane should save queued data but also discard any useful pages behind the abandoned one.
- INFERRED — A five-second outage on the same connection should continue incomplete pages without another request. A new connection needs a scoped resume point and at least one new request, or it re-fetches an incomplete page.
- INFERRED — On a 32-session fanout a per-session page count will multiply. Bounding aggregate outstanding bytes or starting only one background fill at a time should protect live better.
- INFERRED — Smaller wire chunks should help if cancellation can interrupt at chunk boundaries, or if the store can apply useful contiguous content before the page completes. Splitting writes alone should give little benefit. Newest-first may improve the first visible content at the cost of delaying an atomic page read.
