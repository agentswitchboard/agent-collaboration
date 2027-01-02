use serde::{Deserialize, Serialize};

/// How the Host keeps a provider's prompt cache warm: one short prompt every
/// `every_minutes` to an idle session, up to `max_pings` times after its last real turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CacheWarmSetting {
    pub enabled: bool,
    pub every_minutes: u32,
    pub max_pings: u32,
}

impl CacheWarmSetting {
    /// Claude's default, matching Central's compiled 55m / 3 pings.
    pub const CLAUDE_DEFAULT: Self = Self {
        enabled: true,
        every_minutes: 55,
        max_pings: 3,
    };

    /// Antigravity's default, matching Central's compiled 23m / 2 pings.
    pub const ANTIGRAVITY_DEFAULT: Self = Self {
        enabled: true,
        every_minutes: 23,
        max_pings: 2,
    };
}

/// Claude's default; Antigravity's is [`CacheWarmSetting::ANTIGRAVITY_DEFAULT`]
/// and Cursor has none (off unless its entry says otherwise).
impl Default for CacheWarmSetting {
    fn default() -> Self {
        Self::CLAUDE_DEFAULT
    }
}

fn present_count<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}

impl<'de> Deserialize<'de> for CacheWarmSetting {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Setting {
            enabled: bool,
            every_minutes: u32,
            #[serde(default, deserialize_with = "present_count")]
            max_pings: Option<u32>,
            #[serde(default, deserialize_with = "present_count")]
            for_hours: Option<u32>,
        }
        let Setting {
            enabled,
            every_minutes,
            max_pings,
            for_hours,
        } = Setting::deserialize(deserializer)?;
        if every_minutes == 0 {
            return Err(D::Error::custom("cacheWarm everyMinutes must be positive"));
        }
        let max_pings = match (max_pings, for_hours) {
            (Some(0), None) => return Err(D::Error::custom("cacheWarm maxPings must be positive")),
            (Some(n), None) => n,
            (None, Some(0)) => return Err(D::Error::custom("cacheWarm forHours must be positive")),
            (None, Some(hours)) => {
                let count = (u64::from(hours) * 60 - 1) / u64::from(every_minutes);
                u32::try_from(count.max(1)).unwrap_or(u32::MAX)
            }
            _ => {
                return Err(D::Error::custom(
                    "cacheWarm requires exactly one of maxPings and forHours",
                ));
            }
        };
        Ok(Self {
            enabled,
            every_minutes,
            max_pings,
        })
    }
}
