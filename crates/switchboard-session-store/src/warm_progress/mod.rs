//! Durable ping budget. A reservation survives an unknown dispatch outcome.
use crate::ProviderOperationStoreError as StoreError;
mod store_access;
use collaboration_protocol::SessionRef;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum WarmStop {
    CacheMissed,
    PingBudgetExhausted,
    LatePingDropped,
    WarmRefused,
}

impl WarmStop {
    fn code(self) -> &'static str {
        match self {
            Self::CacheMissed => "cache_missed",
            Self::PingBudgetExhausted => "ping_budget_exhausted",
            Self::LatePingDropped => "late_ping_dropped",
            Self::WarmRefused => "warm_refused",
        }
    }

    fn decode(value: &str) -> Result<Self, StoreError> {
        match value {
            "cache_missed" => Ok(Self::CacheMissed),
            "ping_budget_exhausted" => Ok(Self::PingBudgetExhausted),
            "late_ping_dropped" => Ok(Self::LatePingDropped),
            "warm_refused" => Ok(Self::WarmRefused),
            _ => Err(StoreError::InvalidRecord),
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct WarmProgress {
    pub last_real_end_ms: i64,
    pub last_turn_end_ms: i64,
    pub pings_sent: u32,
    pub stopped: Option<WarmStop>,
}

#[derive(Debug)]
pub struct WarmReservation {
    target: SessionRef,
    input: String,
    anchor: Option<i64>,
    previous_end: Option<i64>,
    previous_count: Option<i64>,
    previous_stop: Option<String>,
    reserved_count: i64,
}
