//! A fresh write ID for a caller that sent none: a UUIDv7 stamped from the injected clock,
//! never from ambient time.
use collaboration_protocol::central_tool_port::RequestId;
use router_clock::RuntimeClock;

/// `None` when the clock reads a time a UUIDv7 cannot hold (before 1970, or past its 48-bit
/// millisecond range).
pub(super) fn mint_request_id(clock: &dyn RuntimeClock) -> Option<RequestId> {
    let sampled = clock.utc_now();
    let millis = u64::try_from(sampled.timestamp_millis())
        .ok()
        .filter(|millis| *millis < 1_u64 << 48)?;
    let stamp = uuid::Timestamp::from_unix(
        uuid::ContextV7::new(),
        millis / 1_000,
        sampled.timestamp_subsec_nanos(),
    );
    uuid::Uuid::new_v7(stamp).to_string().parse().ok()
}
