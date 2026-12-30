//! Standalone harness configuration requires no daemon or proxy credentials.
use super::CliContext;
use std::{io::Write, path::PathBuf};
use switchboard_harness_setup::{PersonalSettings, configure_tools};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SetupCommand {
    pub(super) action: switchboard_harness_setup::SetupAction,
    pub(super) home: Option<PathBuf>,
    pub(super) root: Option<PathBuf>,
    pub(super) origin: Option<String>,
    pub(super) json: bool,
}

impl SetupCommand {
    pub(super) fn run(self, context: &CliContext, stdout: &mut impl Write) -> std::io::Result<()> {
        let root = match (self.root, &self.home) {
            (Some(root), _) => root,
            (None, Some(home)) => home.join(super::DEFAULT_ROUTER_ROOT_DIR),
            (None, None) => super::cli_context::default_router_root_option()
                .ok_or_else(|| std::io::Error::other("HOME is not set; pass --router-root"))?,
        };
        let home = self
            .home
            .or_else(|| context.env_var("HOME").map(PathBuf::from))
            .ok_or_else(|| std::io::Error::other("HOME is not set; pass --home"))?;
        let settings = PersonalSettings::in_home(std::path::absolute(home)?);
        let reports = configure_tools(
            &settings,
            &root,
            self.origin.as_deref().unwrap_or("http://127.0.0.1:19742"),
            self.action,
        )?;
        if self.json {
            serde_json::to_writer(&mut *stdout, &reports)?;
            writeln!(stdout)?;
        } else {
            for report in reports {
                writeln!(stdout, "{} {}", report.status, report.path.display())?;
                for conflict in report.conflicts {
                    writeln!(stdout, "  skipped conflict: {conflict}")?;
                }
                for change in report.changes {
                    writeln!(stdout, "  {change}")?;
                }
            }
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "setup_command_test.rs"]
mod tests;
