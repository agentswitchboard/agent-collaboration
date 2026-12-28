use serde::{Deserialize, Serialize};

/// How the Host keeps a provider's prompt cache warm: one short prompt every
/// `every_minutes` to an idle session, for `for_hours` after its last real turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CacheWarmSetting {
    pub enabled: bool,
    pub every_minutes: u32,
    pub for_hours: u32,
}

impl CacheWarmSetting {
    /// Claude's default, matching Central's compiled 55m / 3h.
    pub const CLAUDE_DEFAULT: Self = Self {
        enabled: true,
        every_minutes: 55,
        for_hours: 3,
    };

    /// Antigravity's default, matching Central's compiled 25m / 3h.
    pub const ANTIGRAVITY_DEFAULT: Self = Self {
        enabled: true,
        every_minutes: 25,
        for_hours: 3,
    };
}

/// Claude's default; Antigravity's is [`CacheWarmSetting::ANTIGRAVITY_DEFAULT`]
/// and Cursor has none (off unless its entry says otherwise).
impl Default for CacheWarmSetting {
    fn default() -> Self {
        Self::CLAUDE_DEFAULT
    }
}
