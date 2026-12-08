//! The read service's bounds. Every one is a number the composition root may set; the
//! defaults are the design's figures where it names one.

use std::time::Duration;

/// The bounds one read service holds every reader to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReadLimits {
    /// Pins one connection may hold at once; the next is refused (A17: 8).
    pub pins_per_connection: usize,
    /// Pins the whole Router may hold at once, across connections (A17).
    pub pins_total: usize,
    /// How long a pin lasts from when it was taken: five minutes (A16). Using it never
    /// extends it.
    pub pin_lifetime: Duration,
    /// The most hits one search result set keeps (A18: 2,000).
    pub search_hit_cap: usize,
    /// The most hits one search page returns (A18: 50).
    pub search_page_hits: u32,
    /// How long a search result set can be paged from when it was made (A18: 30 s).
    pub search_result_lifetime: Duration,
    /// Result sets the Router keeps at once; the oldest goes first.
    pub search_results_total: usize,
    /// How often coalesced live text is sent to a follower (R37: about 10 a second).
    pub text_batch_interval: Duration,
    /// The most bytes of a running tool's output a follower is sent before its finish (R37).
    pub tool_output_cap_bytes: usize,
    /// Saved events read from the log per replay step of a follow.
    pub replay_batch_events: u32,
    /// How long one unary read may take before it ends cancelled or timed out.
    pub call_deadline: Duration,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            pins_per_connection: 8,
            pins_total: 512,
            pin_lifetime: Duration::from_secs(300),
            search_hit_cap: 2_000,
            search_page_hits: 50,
            search_result_lifetime: Duration::from_secs(30),
            search_results_total: 64,
            text_batch_interval: Duration::from_millis(100),
            tool_output_cap_bytes: 16 * 1024,
            replay_batch_events: 64,
            call_deadline: Duration::from_secs(10),
        }
    }
}
