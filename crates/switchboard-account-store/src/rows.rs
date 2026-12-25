use Error::Unavailable;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError as Error, CreditUsagePolicy,
    HarnessAuthMethod, ProfileAdminStatus, ProfileLabel, WeeklyQuotaFloorBps,
};

macro_rules! storage_tags {
    ($encode:ident, $decode:ident, $name:ident, $($variant:ident => $tag:literal),+) => {
        pub(super) fn $encode(value: $name) -> &'static str {
            match value {
                $($name::$variant => $tag),+
            }
        }

        fn $decode(raw: &str) -> Result<$name, Error> {
            match raw {
                $($tag => Ok($name::$variant),)+
                _ => Err(Unavailable)
            }
        }
    };
}

storage_tags!(harness_tag, decode_harness, AccountHarnessKind,
    Codex => "codex",
    Claude => "claude",
    Antigravity => "antigravity",
    GrokBuild => "grok_build",
    Cursor => "cursor"
);
storage_tags!(credit_policy_tag, decode_credit_policy, CreditUsagePolicy,
    Allow => "allow",
    Disallow => "disallow"
);
storage_tags!(admin_tag, decode_admin, ProfileAdminStatus,
    Enabled => "enabled",
    Draining => "draining",
    Disabled => "disabled",
    Retired => "retired"
);
storage_tags!(auth_method_tag, decode_auth_method, HarnessAuthMethod,
    OAuth => "oauth",
    SetupToken => "setup_token",
    ApiKey => "api_key"
);

pub(super) struct ProfileRow {
    pub id: String,
    pub harness: String,
    pub label: String,
    pub owner_person_id: String,
    pub auth_method: String,
    pub local_principal_digest: Option<String>,
    pub admin_status: String,
    pub credit_usage_policy: String,
    pub weekly_quota_floor_bps: Option<i64>,
    pub principal_slot_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TryFrom<ProfileRow> for AccountProfile {
    type Error = Error;
    fn try_from(row: ProfileRow) -> Result<Self, Error> {
        if row.created_at < 0 || row.updated_at < row.created_at || row.label.trim() != row.label {
            return Err(Unavailable);
        }
        Ok(AccountProfile {
            profile_id: row.id.try_into().map_err(|_| Unavailable)?,
            harness: decode_harness(&row.harness)?,
            label: ProfileLabel::try_from(row.label).map_err(|_| Unavailable)?,
            owner_person_id: row.owner_person_id.try_into().map_err(|_| Unavailable)?,
            auth_method: decode_auth_method(&row.auth_method)?,
            local_principal_digest: row
                .local_principal_digest
                .map(TryInto::try_into)
                .transpose()
                .map_err(|_| Unavailable)?,
            admin_status: decode_admin(&row.admin_status)?,
            principal_slot_id: row
                .principal_slot_id
                .map(TryInto::try_into)
                .transpose()
                .map_err(|_| Unavailable)?,
            credit_usage_policy: decode_credit_policy(&row.credit_usage_policy)?,
            weekly_quota_floor_bps: row
                .weekly_quota_floor_bps
                .map(|raw| {
                    WeeklyQuotaFloorBps::try_from(u16::try_from(raw).map_err(|_| Unavailable)?)
                        .map_err(|_| Unavailable)
                })
                .transpose()?,
            created_at_ms: row.created_at,
            updated_at_ms: row.updated_at,
        })
    }
}

/// Called only after a successful query. Invalid domain values stay on disk.
pub(super) fn readable_rows<R, T: TryFrom<R, Error = Error>>(
    rows: Vec<R>,
    id: impl Fn(&R) -> &str,
    unreadable_ids: &mut Vec<String>,
) -> Vec<T> {
    let mut readable = Vec::with_capacity(rows.len());
    for row in rows {
        let record_id = id(&row).to_owned();
        match T::try_from(row) {
            Ok(value) => readable.push(value),
            Err(_) => unreadable_ids.push(record_id),
        }
    }
    readable
}

pub(super) fn changed(
    result: Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>,
) -> Result<(), Error> {
    match result {
        Ok(row) if row.rows_affected() == 1 => Ok(()),
        _ => Err(Unavailable),
    }
}
