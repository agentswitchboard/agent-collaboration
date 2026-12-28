//! One agent advertisement replaces both inventories, even if only one changed.
use crate::SkillView;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfferedCommand {
    pub name: String,
    pub description: String,
    pub input_hint: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderOffers {
    pub skills: SkillView,
    pub offered_commands: Vec<OfferedCommand>,
}

impl From<SkillView> for ProviderOffers {
    fn from(skills: SkillView) -> Self {
        Self {
            skills,
            offered_commands: Vec::new(),
        }
    }
}
