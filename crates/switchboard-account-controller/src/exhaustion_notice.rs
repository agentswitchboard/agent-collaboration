#![deny(clippy::wildcard_enum_match_arm)]

use crate::SelectionError;
use std::fmt::Write;
use switchboard_account_contracts::{
    AccountProfileId, AccountRouterHookEvent as Event, CreditUsagePolicy, CreditsSummary,
    ExhaustionEpisodeId, ExhaustionScope, ProfileExhaustionBreakdown, ProfileIneligibilityReason,
    ProfileLoadSnapshot,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExhaustionNoticeId {
    Pool(ExhaustionEpisodeId),
    Pinned(switchboard_account_contracts::AccountRouterHookEventId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedExhaustionNotice {
    pub id: ExhaustionNoticeId,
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

pub fn safe_label(label: &switchboard_account_contracts::ProfileLabel) -> &str {
    let value = label.as_str();
    if value.contains(['@', '/', '\\'])
        || value.to_ascii_lowercase().contains("bearer ")
        || value.contains("sk-")
        || AccountProfileId::try_from(value.to_owned()).is_ok()
    {
        "private"
    } else {
        value
    }
}

const SIGN_IN_PLACE: &str =
    "in Switchboard on the Machines page, under \"Harnesses & accounts\" on this Mac.";

/// Explain a refusal at the point where the caller can still choose what to do.
pub fn account_refusal(
    label: &switchboard_account_contracts::ProfileLabel,
    reason: ProfileIneligibilityReason,
    limit: Option<&str>,
    reset: Option<i64>,
    pinned: bool,
) -> String {
    use ProfileIneligibilityReason as R;
    let label = safe_label(label);
    let account = if pinned {
        format!("This session belongs to account \"{label}\", which")
    } else {
        format!("Account \"{label}\"")
    };
    let sign_in = format!("The owner can sign in again {SIGN_IN_PLACE}");
    let other = "Choose another account or ask the owner.";
    let retry = "Try again. The Router keeps starting the program.";
    let until = reset
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|t| {
            format!(
                "until {}",
                t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M %Z")
            )
        })
        .unwrap_or_else(|| "until the allowance resets".to_owned());
    let limit = limit
        .filter(|s| !s.contains('@') && !s.starts_with("sk-"))
        .unwrap_or("this model");
    let allowance = |name: &str| {
        format!(
            "{account} has no allowance left for {limit} ({name}). Wait {until}, or choose another account or model."
        )
    };
    let mut text = match reason {
        R::SignedOut => format!("{account} is not signed in. {sign_in}"),
        R::ReauthRequired => format!(
            "{account} needs a new sign-in because its sign-in has ended or was revoked. {sign_in}"
        ),
        R::AuthUnavailable => format!(
            "{account} has a sign-in the Router could not check just now. Try again in a minute. There is no evidence that the sign-in has ended."
        ),
        R::PrincipalMismatch => format!(
            "{account} has another person's login in its folder. Sign in with the account it was added with."
        ),
        R::Disabled => format!("{account} was switched off by its owner. {other}"),
        R::Draining => format!("{account} is being emptied by its owner. {other}"),
        R::Retired => format!("{account} was removed by its owner. {other}"),
        R::RateLimitReached => allowance("rate limit"),
        R::BucketExhausted => allowance("model limit"),
        R::BelowWeeklyQuotaFloor => allowance("weekly quota floor"),
        R::SpendControlReached => allowance("spending limit"),
        R::OrdinaryUsageDisallowed => allowance("ordinary usage limit"),
        R::CreditsBlockedByPolicy => format!(
            "{account} has only paid credits left and the owner has not allowed them. Ask the owner to allow credits for it, or wait {until}."
        ),
        R::CooldownActive => format!("{account} is restarting its program. {retry}"),
        R::QuotaUnavailable => format!(
            "{account} failed its weekly usage check. No current weekly reading is available to verify the quota floor."
        ),
        R::RuntimeUnhealthy => format!("{account} has no running program. {retry}"),
        R::OwnerMismatch => format!("{account} belongs to someone else. Choose another account."),
        R::HarnessMismatch => {
            format!("{account} belongs to another program. Choose another account.")
        }
    };
    if pinned {
        text.push_str(" The session stays with it.");
    }
    text
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PinnedRefusal {
    pub profile_id: AccountProfileId,
    pub reason: ProfileIneligibilityReason,
    message: String,
}

impl PinnedRefusal {
    pub(crate) fn new(
        candidate: &switchboard_account_machines::SelectionCandidate,
        reason: ProfileIneligibilityReason,
        limit: Option<&str>,
        now: i64,
    ) -> Self {
        Self {
            profile_id: candidate.profile_id,
            reason,
            message: account_refusal(
                &candidate.label,
                reason,
                limit,
                candidate.earliest_blocking_reset(limit, now),
                true,
            ),
        }
    }
}

fn details(
    limit: Option<&str>,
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
            "\n{} auth_method={:?} active_sessions={} in_flight_reservations={} five_min_load_units={} run_rate_bps_per_hour={}",
            account_refusal(
                &profile.label,
                profile.reason,
                limit,
                profile
                    .windows
                    .iter()
                    .filter_map(|w| w.resets_at_ms)
                    .min()
                    .or(reset),
                false
            ),
            profile.auth_method,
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
    format_selection_refusal(scope, error, None)
}

pub fn format_selection_refusal(
    scope: &ExhaustionScope,
    error: &SelectionError,
    limit: Option<&str>,
) -> String {
    let rendered = selection_text(scope, error, limit);
    // The provider failure field (NonEmptyText) holds 4,096 UTF-8 bytes.
    // Preserve whole explanations and explicitly direct overflow to the page.
    const MAX_FAILURE_BYTES: usize = 4096;
    if rendered.len() <= MAX_FAILURE_BYTES {
        return rendered;
    }
    let more = "\nSee the Machines page in Switchboard for the remaining accounts.";
    let mut bounded = String::new();
    for line in rendered.lines() {
        if bounded.len() + line.len() + 1 + more.len() > MAX_FAILURE_BYTES {
            break;
        }
        if !bounded.is_empty() {
            bounded.push('\n');
        }
        bounded.push_str(line);
    }
    bounded.push_str(more);
    bounded
}

fn selection_text(scope: &ExhaustionScope, error: &SelectionError, limit: Option<&str>) -> String {
    let exhaustion = match error {
        SelectionError::Busy(_) => return error.to_string(),
        SelectionError::NoneAvailable(details) => {
            let mut text = error.to_string();
            if details.per_profile_breakdowns.is_empty() {
                let harness = scope.harness.display_name();
                let _ = write!(
                    text,
                    "\nNo {harness} account is added or signed in. The owner can sign in {SIGN_IN_PLACE}"
                );
            }
            for row in &details.per_profile_breakdowns {
                if let Some(failure) = details.weekly_usage_failures.get(&row.profile_id) {
                    use switchboard_account_machines::WeeklyUsageFailure;
                    let why = match failure {
                        WeeklyUsageFailure::ProbeUnavailable => "the usage probe failed",
                        WeeklyUsageFailure::MissingWindow => "the response had no weekly window",
                        WeeklyUsageFailure::StaleWindow => "the last weekly window is stale",
                    };
                    let _ = write!(
                        text,
                        "\n{} weekly usage check for account \"{}\": {why}. There is no fresh weekly quota to verify the floor. Retrying now.",
                        scope.harness.display_name(),
                        safe_label(&row.label)
                    );
                    continue;
                }
                let _ = write!(
                    text,
                    "\n{}",
                    account_refusal(
                        &row.label,
                        row.reason,
                        limit,
                        row.windows.iter().filter_map(|w| w.resets_at_ms).min(),
                        false
                    )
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
        limit,
        scope,
        *earliest_reset_at_ms,
        *time_until_earliest_reset_ms,
        per_profile_breakdowns,
        &[],
    )
}

pub fn format_exhaustion_notice(event: &Event) -> Option<RenderedExhaustionNotice> {
    if let Event::SessionPinnedAccountExhausted {
        event_id,
        harness,
        owner_person_id,
        label,
        session,
        reason,
        reset_at_ms,
        time_until_reset_ms,
        failover_headroom_available,
        available_siblings,
        observed_at_ms,
        ..
    } = event
    {
        let action = if *failover_headroom_available {
            "Wait for the reset or start a new session on another account."
        } else {
            "Wait for the reset. No sibling account is known to have capacity."
        };
        return Some(RenderedExhaustionNotice {
            id: ExhaustionNoticeId::Pinned(*event_id),
            scope: ExhaustionScope {
                machine_id: session.machine_id.clone(),
                harness: *harness,
                owner_person_id: owner_person_id.clone(),
            },
            observed_at_ms: *observed_at_ms,
            earliest_reset_at_ms: *reset_at_ms,
            time_until_earliest_reset_ms: *time_until_reset_ms,
            summary_text: format!(
                "Pinned account exhausted. {} account \"{}\". Reason {reason:?}. reset_at_ms={} time_until_reset_ms={} failover_headroom_available={failover_headroom_available} available_siblings={available_siblings}. {action}",
                harness.display_name(),
                safe_label(label),
                value(*reset_at_ms),
                duration(*time_until_reset_ms)
            ),
        });
    }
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
        None,
        scope,
        *earliest_reset_at_ms,
        *time_until_earliest_reset_ms,
        per_profile_breakdowns,
        load_snapshot,
    );
    let _ = write!(
        summary_text,
        "\nepisode_id={} failover_headroom_available=false observed_at_ms={observed_at_ms} affected_sessions={}",
        String::from(*episode_id),
        affected_sessions.len()
    );
    for session in affected_sessions {
        let name = session.session_id.as_str();
        if !name.contains(['@', '/', '\\'])
            && !name.contains("sk-")
            && !name.to_ascii_lowercase().contains("bearer ")
        {
            let _ = write!(summary_text, " {name:?}");
        }
    }
    Some(RenderedExhaustionNotice {
        id: ExhaustionNoticeId::Pool(*episode_id),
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
