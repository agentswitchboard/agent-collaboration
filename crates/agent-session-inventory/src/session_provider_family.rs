use collaboration_client::protocol::ProviderKind;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionProviderFamily {
    Codex,
    External(ProviderKind),
    Custom(String),
    Unclassified,
}

impl SessionProviderFamily {
    pub fn label(&self) -> &str {
        match self {
            Self::Codex => "Codex",
            Self::External(ProviderKind::ClaudeCode) => "Claude Code",
            Self::External(ProviderKind::Cursor) => "Cursor",
            Self::External(ProviderKind::Antigravity) => "Antigravity",
            Self::Custom(label) => label,
            Self::Unclassified => "Unclassified",
        }
    }
}
