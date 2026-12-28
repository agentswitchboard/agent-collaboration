//! Our skills in the programs that a person opens. They come with the Router, so their text
//! fits the version that runs.
mod installed_text;
mod mac_owner;
mod programs;
mod setup;
mod skill_folder;
mod skill_texts;
mod switch;

pub use mac_owner::{NotThisMacsUser, may_change};
pub use programs::AgentProgram;
pub use setup::{AgentSkills, SetupReason, SkillReport, SkillState, Unchanged};
pub use skill_texts::{SKILLS, Skill, SkillFile};
pub use switch::{SwitchProblem, is_enabled};
