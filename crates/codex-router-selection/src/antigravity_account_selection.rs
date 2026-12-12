//! Rank native profiles independently of the HTTP proxy's account model.
use chrono::{DateTime, TimeDelta, Utc};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelFamily {
    Gemini,
    ThirdParty,
}

impl ModelFamily {
    pub fn for_model(model: Option<&str>) -> Self {
        match model {
            Some(id) if !id.is_empty() && !id.starts_with("gemini-") => Self::ThirdParty,
            _ => Self::Gemini,
        }
    }
}

pub const FRESHNESS: TimeDelta = TimeDelta::minutes(5);

#[derive(Clone, Debug)]
pub struct QuotaWindowBucket {
    pub id: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_at: Option<DateTime<Utc>>,
    pub disabled: bool,
}
#[derive(Clone, Debug)]
pub enum FamilyQuotaReading {
    Known(Vec<QuotaWindowBucket>),
    Unknown,
}
#[derive(Clone, Debug)]
pub struct AccountQuotaSnapshot {
    pub read_at: DateTime<Utc>,
    pub gemini: FamilyQuotaReading,
    pub third_party: FamilyQuotaReading,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Capacity {
    Known(f64),
    Unknown,
    Exhausted(Option<DateTime<Utc>>),
}

impl AccountQuotaSnapshot {
    fn buckets(&self, family: ModelFamily) -> &[QuotaWindowBucket] {
        match match family {
            ModelFamily::Gemini => &self.gemini,
            ModelFamily::ThirdParty => &self.third_party,
        } {
            FamilyQuotaReading::Known(buckets) => buckets,
            FamilyQuotaReading::Unknown => &[],
        }
    }
    pub fn needs_refresh(&self, family: ModelFamily, now: DateTime<Utc>) -> bool {
        self.read_at > now
            || now - self.read_at > FRESHNESS
            || self.buckets(family).iter().any(|b| {
                !b.disabled && b.remaining_fraction == 0.0 && b.reset_at.is_some_and(|r| now >= r)
            })
    }
    fn capacity(&self, family: ModelFamily, now: DateTime<Utc>) -> Capacity {
        if self.read_at > now || now - self.read_at > FRESHNESS {
            return Capacity::Unknown;
        }
        let mut minimum: Option<f64> = None;
        let mut exhausted: Option<Option<DateTime<Utc>>> = None;
        let mut expired = false;
        for bucket in self.buckets(family).iter().filter(|b| !b.disabled) {
            let fraction = bucket.remaining_fraction;
            if !(0.0..=1.0).contains(&fraction) {
                return Capacity::Unknown;
            }
            if fraction == 0.0 {
                if bucket.reset_at.is_some_and(|r| now >= r) {
                    expired = true;
                } else {
                    exhausted = Some(exhausted.flatten().max(bucket.reset_at));
                }
            }
            minimum = Some(fraction.min(minimum.unwrap_or(1.0)));
        }
        match (exhausted, minimum, expired) {
            (Some(reset), _, _) => Capacity::Exhausted(reset),
            (None, Some(f), false) => Capacity::Known(f),
            _ => Capacity::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExhaustionMark {
    pub observed_at: DateTime<Utc>,
    pub reset_at: Option<DateTime<Utc>>,
}
impl ExhaustionMark {
    pub fn expired(self, now: DateTime<Utc>) -> bool {
        self.reset_at
            .map_or_else(|| now - self.observed_at >= FRESHNESS, |r| now >= r)
    }
}

pub fn family_capacity(
    snapshot: Option<&AccountQuotaSnapshot>,
    mark: Option<ExhaustionMark>,
    family: ModelFamily,
    now: DateTime<Utc>,
) -> Capacity {
    let current = snapshot.map_or(Capacity::Unknown, |s| s.capacity(family, now));
    if let Some(mark) = mark
        && !mark.expired(now)
        && !(matches!(current, Capacity::Known(_))
            && snapshot.is_some_and(|s| s.read_at > mark.observed_at))
    {
        return Capacity::Exhausted(mark.reset_at);
    }
    current
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccountEligibility {
    Available(Capacity),
    NeedsSignIn,
    Reauthenticating,
    PrincipalMismatch,
    RuntimeUnavailable,
}

#[derive(Clone, Copy, Debug)]
pub struct Candidate<Id> {
    pub account_id: Id,
    pub eligibility: AccountEligibility,
    pub live_sessions: usize,
    pub create_in_flight: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SelectionError<Id> {
    NoEligibleAccount(Vec<(Id, AccountEligibilityReason)>),
    AllEligibleAccountsCreating,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountEligibilityReason {
    QuotaExhausted(Option<DateTime<Utc>>),
    NeedsSignIn,
    Reauthenticating,
    PrincipalMismatch,
    RuntimeUnavailable,
}

impl AccountEligibility {
    fn headroom(self) -> Result<Option<f64>, AccountEligibilityReason> {
        match self {
            Self::Available(Capacity::Known(f)) => Ok(Some(f)),
            Self::Available(Capacity::Unknown) => Ok(None),
            Self::Available(Capacity::Exhausted(reset)) => {
                Err(AccountEligibilityReason::QuotaExhausted(reset))
            }
            Self::NeedsSignIn => Err(AccountEligibilityReason::NeedsSignIn),
            Self::Reauthenticating => Err(AccountEligibilityReason::Reauthenticating),
            Self::PrincipalMismatch => Err(AccountEligibilityReason::PrincipalMismatch),
            Self::RuntimeUnavailable => Err(AccountEligibilityReason::RuntimeUnavailable),
        }
    }
}

pub fn select_antigravity_account<Id: Copy + Ord>(
    candidates: &[Candidate<Id>],
) -> Result<Id, SelectionError<Id>> {
    let mut excluded = Vec::new();
    let mut occupied = false;
    let best = candidates
        .iter()
        .filter_map(|c| match c.eligibility.headroom() {
            Err(reason) => {
                excluded.push((c.account_id, reason));
                None
            }
            Ok(_) if c.create_in_flight => {
                occupied = true;
                None
            }
            Ok(f) => Some((c, f)),
        })
        .min_by(|(a, x), (b, y)| {
            y.partial_cmp(x)
                .unwrap_or(Ordering::Equal)
                .then(a.live_sessions.cmp(&b.live_sessions))
                .then(a.account_id.cmp(&b.account_id))
        });
    match best {
        Some((candidate, _)) => Ok(candidate.account_id),
        None if occupied => Err(SelectionError::AllEligibleAccountsCreating),
        None => Err(SelectionError::NoEligibleAccount(excluded)),
    }
}

#[cfg(test)]
#[path = "antigravity_account_selection_test.rs"]
mod tests;
