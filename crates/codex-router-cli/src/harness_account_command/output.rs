use super::Error;
use serde_json::{Map, Value, json};
use std::io::Write;
use switchboard_account_contracts::{AccountProfile, CreditUsagePolicy};

pub(super) enum Output {
    LiveStatus {
        report: codex_router_host::HarnessAccountsStatusReport,
        single: bool,
    },
    StoredStatus {
        disabled: bool,
        rows: Vec<AccountProfile>,
        single: bool,
    },
    List {
        rows: Vec<AccountProfile>,
        organization_accounts: u64,
        unreadable: usize,
    },
    Profile(AccountProfile),
    Synced(AccountProfile),
    Sealed(AccountProfile),
    LoggedIn(AccountProfile),
    // Device login writes its challenge before waiting for completion.
    DeviceLogin,
}

fn profile_json(profile: &AccountProfile) -> Map<String, Value> {
    Map::from_iter([
        ("profile_id".into(), json!(profile.profile_id)),
        ("label".into(), json!(profile.label)),
        ("harness".into(), json!(profile.harness)),
        (
            "credit_usage_policy".into(),
            json!(profile.credit_usage_policy),
        ),
        ("owner_person_id".into(), json!(profile.owner_person_id)),
        ("auth_method".into(), json!(profile.auth_method)),
        ("admin_status".into(), json!(profile.admin_status)),
        (
            "weekly_quota_floor_bps".into(),
            json!(profile.weekly_quota_floor_bps),
        ),
    ])
}

fn write_profile(out: &mut impl Write, p: &AccountProfile) -> std::io::Result<()> {
    writeln!(
        out,
        "Switchboard {}  {}  {:?}  harness={:?}  credit_usage_policy={}  weekly floor {}",
        String::from(p.profile_id),
        p.label.as_str(),
        p.admin_status,
        p.harness,
        match p.credit_usage_policy {
            CreditUsagePolicy::Allow => "allow",
            CreditUsagePolicy::Disallow => "disallow",
        },
        p.weekly_quota_floor_bps
            .map_or_else(|| "clear".into(), |v| format!("{} bps", v.as_bps()))
    )
}

impl Output {
    pub(super) fn write(self, out: &mut impl Write, json: bool) -> Result<(), Error> {
        if json {
            let response = match self {
                Self::DeviceLogin => return Ok(()),
                Self::LiveStatus { report, single } => {
                    let mut data = if single {
                        json!(report.profiles.first().ok_or(Error::UnknownProfile)?)
                    } else {
                        json!(&report)
                    };
                    let fields = data
                        .as_object_mut()
                        .ok_or(Error::StatusUnavailable("Invalid live profile report"))?;
                    fields.insert("source".into(), json!("live"));
                    fields.insert("live_runtime".into(), json!("enabled"));
                    fields.insert("reporter_fault".into(), json!(report.reporter_fault));
                    data
                }
                Self::StoredStatus {
                    disabled,
                    rows,
                    single,
                } => {
                    let mut data = if single {
                        Value::Object(profile_json(rows.first().ok_or(Error::UnknownProfile)?))
                    } else {
                        json!({"profiles":rows.iter().map(profile_json).collect::<Vec<_>>()})
                    };
                    let fields = data
                        .as_object_mut()
                        .ok_or(Error::StatusUnavailable("Invalid stored profile report"))?;
                    fields.insert("source".into(), json!("stored"));
                    fields.insert(
                        "live_runtime".into(),
                        json!(if disabled { "disabled" } else { "not_running" }),
                    );
                    data
                }
                Self::List { rows, .. } => {
                    Value::Array(rows.iter().map(profile_json).map(Value::Object).collect())
                }
                Self::Profile(p) => Value::Object(profile_json(&p)),
                Self::Synced(p) => {
                    let mut row = profile_json(&p);
                    row.insert("synced".into(), json!(true));
                    row.insert("discovery_status".into(), json!("unchecked"));
                    Value::Object(row)
                }
                Self::Sealed(p) => {
                    let mut row = profile_json(&p);
                    row.insert("sealed".into(), json!(true));
                    Value::Object(row)
                }
                Self::LoggedIn(p) => {
                    let mut row = profile_json(&p);
                    row.insert("logged_in".into(), json!(true));
                    Value::Object(row)
                }
            };
            writeln!(out, "{response}")?;
        } else {
            match self {
                Self::DeviceLogin => {}
                Self::LiveStatus { report, .. } => crate::doctor_command::render::write_accounts(
                    out,
                    &crate::doctor_command::AccountInspection::Live(report),
                )?,
                Self::StoredStatus { disabled, rows, .. } => {
                    let why = if disabled {
                        "harness_accounts_v2 is off"
                    } else {
                        "Host not running"
                    };
                    writeln!(out, "{why} — showing stored config only")?;
                    for row in rows {
                        write_profile(out, &row)?;
                    }
                }
                Self::List {
                    rows,
                    organization_accounts,
                    unreadable,
                } => {
                    for profile in rows {
                        write_profile(out, &profile)?;
                    }
                    if unreadable > 0 {
                        let (noun, verb) = if unreadable == 1 {
                            ("record", "is")
                        } else {
                            ("records", "are")
                        };
                        writeln!(
                            out,
                            "{unreadable} account {noun} on this Mac cannot be read and {verb} not used."
                        )?;
                    }
                    if organization_accounts > 0 {
                        let subject = if organization_accounts == 1 {
                            "organization account is"
                        } else {
                            "organization accounts are"
                        };
                        writeln!(
                            out,
                            "{organization_accounts} {subject} kept on this Mac but not used because Switchboard has no organization accounts."
                        )?;
                    }
                }
                Self::Profile(p) => write_profile(out, &p)?,
                Self::Synced(p) => writeln!(
                    out,
                    "Synced {:?} profile {} from local files (discovery unchecked)",
                    p.harness,
                    String::from(p.profile_id)
                )?,
                Self::Sealed(p) => writeln!(
                    out,
                    "Sealed {:?} credential for profile {}. It is used from the account's next start: a program that already runs keeps the old one.",
                    p.harness,
                    String::from(p.profile_id)
                )?,
                Self::LoggedIn(p) => writeln!(
                    out,
                    "Logged in to Codex profile {} with an API key",
                    String::from(p.profile_id)
                )?,
            }
        }
        Ok(())
    }
}
