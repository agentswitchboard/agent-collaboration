#![deny(clippy::wildcard_enum_match_arm)]

use crate::SelectionError;
use std::fmt::Write;
use switchboard_account_contracts::{
    AccountProfileId, AccountRouterHookEvent as Event, CreditUsagePolicy, CreditsSummary,
    ExhaustionEpisodeId, ExhaustionScope, ProfileExhaustionBreakdown, ProfileIneligibilityReason,
    ProfileLoadSnapshot,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedExhaustionNotice {
    pub episode_id: ExhaustionEpisodeId,
    pub observed_at_ms: i64,
    pub scope: ExhaustionScope,
    pub earliest_reset_at_ms: Option<i64>,
    pub time_until_earliest_reset_ms: Option<i64>,
    pub summary_text: String,
}

fn value<T: ToString>(number: Option<T>) -> String {
    number.map_or_else(|| "unknown".into(), |n| n.to_string())
}

fn duration(ms: Option<i64>) -> String {
    ms.map_or_else(
        || "unknown".into(),
        |n| format!("{n} ({}m{}s)", n / 60000, n / 1000 % 60),
    )
}

enum Audience {
    Agent,
    Human,
}

fn details(
    audience: Audience,
    scope: &ExhaustionScope,
    reset: Option<i64>,
    left: Option<i64>,
    profiles: &[ProfileExhaustionBreakdown],
    loads: &[(AccountProfileId, ProfileLoadSnapshot)],
) -> String {
    let mut text = format!(
        "All accounts exhausted. Staying with the same provider. harness={:?} machine_id={} owner_person_id={}\nearliest_reset_at_ms={} time_until_earliest_reset_ms={}",
        scope.harness,
        scope.machine_id.as_str(),
        scope.owner_person_id.as_str(),
        value(reset),
        duration(left)
    );
    for profile in profiles {
        let load = loads
            .iter()
            .find(|(id, _)| *id == profile.profile_id)
            .map_or(profile.load, |(_, load)| *load);
        let _ = write!(
            text,
            "\nprofile_id={} label={:?} auth_method={:?} reason={:?} active_sessions={} in_flight_reservations={} five_min_load_units={} run_rate_bps_per_hour={}",
            String::from(profile.profile_id),
            profile.label.as_str(),
            profile.auth_method,
            profile.reason,
            load.active_sessions,
            load.in_flight_reservations,
            load.five_min_load_units,
            value(load.run_rate_bps_per_hour)
        );
        let policy = match profile.credit_policy {
            CreditUsagePolicy::Allow => "allow",
            CreditUsagePolicy::Disallow => "disallow",
        };
        let floor = profile.weekly_quota_floor_bps.map_or(0, |f| f.as_bps());
        let _ = write!(
            text,
            " credit_policy={policy} weekly_quota_floor_bps={floor}"
        );
        match &profile.credits_summary {
            CreditsSummary::None => {}
            CreditsSummary::AvailableUnknownBalance => {
                text.push_str(" credits available (balance hidden)")
            }
            CreditsSummary::Unlimited => text.push_str(" unlimited credits available"),
            CreditsSummary::Limited { balance } => {
                if balance.is_positive() {
                    let _ = write!(text, " {} credits available", balance.as_str());
                }
            }
        }
        if profile.reason == ProfileIneligibilityReason::CreditsBlockedByPolicy {
            match audience {
                Audience::Agent => text.push_str(
                    ". Paid credits blocked, owner approval required in Switchboard UI or CLI",
                ),
                Audience::Human => {
                    let _ = write!(
                        text,
                        ". Enable paid credits in Switchboard UI or run codex-router harness-account credit-policy {} allow",
                        String::from(profile.profile_id)
                    );
                }
            }
        }
        for window in &profile.windows {
            let bps = window.remaining_bps;
            let _ = write!(
                text,
                "\n  window_minutes={} remaining_bps={bps} ({}.{:02}%) reset_at_ms={} time_until_reset_ms={}",
                window.window_minutes,
                bps / 100,
                bps % 100,
                value(window.resets_at_ms),
                duration(window.time_until_reset_ms)
            );
        }
    }
    text
}

pub fn format_human_exhaustion_refusal(scope: &ExhaustionScope, error: &SelectionError) -> String {
    let exhaustion = match error {
        SelectionError::Busy(_) => return error.to_string(),
        SelectionError::NoneAvailable(details) => {
            let mut text = error.to_string();
            for row in &details.per_profile_breakdowns {
                let _ = write!(
                    text,
                    "\nprofile_id={} label={:?} reason={:?}",
                    String::from(row.profile_id),
                    row.label.as_str(),
                    row.reason
                );
            }
            return text;
        }
        SelectionError::Exhausted(pool) => pool,
    };
    let switchboard_account_machines::SelectionDetails {
        per_profile_breakdowns,
        earliest_reset_at_ms,
        time_until_earliest_reset_ms,
        ..
    } = exhaustion.details();
    details(
        Audience::Human,
        scope,
        *earliest_reset_at_ms,
        *time_until_earliest_reset_ms,
        per_profile_breakdowns,
        &[],
    )
}

pub fn format_exhaustion_notice(event: &Event) -> Option<RenderedExhaustionNotice> {
    let Event::AllAccountsExhausted {
        episode_id,
        scope,
        per_profile_breakdowns,
        load_snapshot,
        earliest_reset_at_ms,
        time_until_earliest_reset_ms,
        affected_sessions,
        observed_at_ms,
        ..
    } = event
    else {
        return None;
    };
    let mut summary_text = details(
        Audience::Agent,
        scope,
        *earliest_reset_at_ms,
        *time_until_earliest_reset_ms,
        per_profile_breakdowns,
        load_snapshot,
    );
    let _ = write!(
        summary_text,
        "\nepisode_id={} observed_at_ms={observed_at_ms} affected_sessions={}",
        String::from(*episode_id),
        affected_sessions.len()
    );
    for session in affected_sessions {
        let _ = write!(summary_text, " {:?}", session.session_id.as_str());
    }
    Some(RenderedExhaustionNotice {
        episode_id: *episode_id,
        observed_at_ms: *observed_at_ms,
        scope: scope.clone(),
        earliest_reset_at_ms: *earliest_reset_at_ms,
        time_until_earliest_reset_ms: *time_until_earliest_reset_ms,
        summary_text,
    })
}

#[cfg(test)]
#[path = "exhaustion_notice_test.rs"]
mod tests;
