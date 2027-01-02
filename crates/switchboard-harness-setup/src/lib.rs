//! Inspection and reversible setup of the person's plain HTTP Router tools.
mod setup_entries;
mod setup_files;
pub use setup_files::{SetupAction, configure_tools};
mod personal_settings;
mod setup_report;

pub use personal_settings::PersonalSettings;
pub use setup_report::{SetupReport, plain_claude_servers};
