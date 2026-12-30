#![deny(clippy::wildcard_enum_match_arm)]
use switchboard_account_contracts::WeeklyQuotaFloorBps;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Floor(pub Option<WeeklyQuotaFloorBps>);
pub(super) fn parse_floor(raw: &str) -> Result<Floor, String> {
    if raw == "clear" {
        return Ok(Floor(None));
    }
    raw.parse::<u16>()
        .ok()
        .and_then(|bps| WeeklyQuotaFloorBps::try_from(bps).ok())
        .map(|floor| Floor(Some(floor)))
        .ok_or_else(|| "weekly floor must be clear or 0..=10000 bps (<= 100%)".to_owned())
}
