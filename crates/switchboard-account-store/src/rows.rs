use Error::Unavailable;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AdapterPortError as Error, CredentialClass,
    CreditUsagePolicy, ProfileAdminStatus, ProfileHomeKind, ProfileLabel, WeeklyQuotaFloorBps,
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
storage_tags!(home_tag, decode_home, ProfileHomeKind,
    DefaultHome => "default_home",
    ManagedIsolated => "managed_isolated"
);

pub(super) struct ProfileRow {
    pub id: String,
    pub harness: String,
    pub label: String,
    pub home_kind: String,
    pub credential_class: String,
    pub owner_person_id: Option<String>,
    pub organization_id: Option<String>,
    pub workspace_id: Option<String>,
    pub admin_status: String,
    pub credit_usage_policy: String,
    pub weekly_quota_floor_bps: Option<i64>,
    pub principal_slot_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(super) fn valid_organization(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

impl TryFrom<ProfileRow> for AccountProfile {
    type Error = Error;
    fn try_from(row: ProfileRow) -> Result<Self, Error> {
        let credential = match (
            row.credential_class.as_str(),
            row.owner_person_id,
            row.organization_id,
            row.workspace_id,
        ) {
            ("personal", Some(owner), None, None) => CredentialClass::Personal {
                owner_person_id: owner.parse().map_err(|_| Unavailable)?,
            },
            ("org_commercial", None, Some(organization_id), Some(workspace))
                if valid_organization(&organization_id) =>
            {
                CredentialClass::OrgCommercial {
                    organization_id,
                    workspace_id: workspace.parse().map_err(|_| Unavailable)?,
                }
            }
            _ => return Err(Unavailable),
        };
        if row.created_at < 0 || row.updated_at < row.created_at || row.label.trim() != row.label {
            return Err(Unavailable);
        }
        Ok(AccountProfile {
            profile_id: row.id.try_into().map_err(|_| Unavailable)?,
            harness: decode_harness(&row.harness)?,
            label: ProfileLabel::try_from(row.label).map_err(|_| Unavailable)?,
            home: decode_home(&row.home_kind)?,
            credential,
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
