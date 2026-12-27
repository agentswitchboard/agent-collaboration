//! Starts the setup of the person's own programs once, after the Router listens.
use std::{path::PathBuf, sync::Arc};
use switchboard_credentials_store::{
    CREDENTIALS_DATABASE, MachineEnrollmentMetadataRow, StoredEnrollmentRowMetadata,
    read_machine_enrollment_row,
};
use switchboard_harness_setup::{
    ClaudeCommand, ClaudeServers, HarnessSetup, NoClaude, PersonalSettings, Program, SetupOutcome,
    SetupReason,
};

/// `claude mcp` in the person's home, when Claude is installed.
#[must_use]
pub fn claude_servers_of(
    settings: &PersonalSettings,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> Arc<dyn ClaudeServers> {
    match crate::global_claude_executable::resolve_bound_claude_executable(&[]) {
        Some(executable) => Arc::new(ClaudeCommand {
            program: Program { executable, clock },
            home: settings.home().to_owned(),
        }),
        None => Arc::new(NoClaude),
    }
}

async fn is_enrolled(root: &std::path::Path) -> bool {
    matches!(
        read_machine_enrollment_row(&root.join(CREDENTIALS_DATABASE)).await,
        Ok(MachineEnrollmentMetadataRow::Found {
            enrollment: StoredEnrollmentRowMetadata::Active { .. },
            ..
        })
    )
}

async fn set_up(
    root: PathBuf,
    settings: PersonalSettings,
    router: switchboard_harness_baseline::RouterEndpoints,
    claude: Arc<dyn ClaudeServers>,
) {
    if !is_enrolled(&root).await {
        return;
    }
    let setup = HarnessSetup {
        root,
        settings,
        claude,
    };
    match setup.apply(&router, SetupReason::RouterStarts).await {
        Ok(SetupOutcome::Done(problems)) => {
            for problem in problems {
                tracing::warn!(
                    %problem,
                    "a program's settings did not get the Router's tools; `codex-router setup show` tells more, and the next start tries again"
                );
            }
        }
        Ok(SetupOutcome::TurnedOff) => {
            tracing::info!("the setup of Claude, Codex and Antigravity is turned off")
        }
        Err(error) => {
            tracing::warn!(%error, "the setup of Claude, Codex and Antigravity did not run")
        }
    }
}

impl super::CollaborationRuntime {
    /// Puts the Router's tools and rules into the person's own programs, beside everything
    /// else that this Router does. Nothing waits for it. `root` is the Router's own folder.
    pub fn start_harness_setup(
        &mut self,
        root: PathBuf,
        settings: PersonalSettings,
        claude: Arc<dyn ClaudeServers>,
    ) {
        let address = self.collaboration_api.local_address();
        let router = crate::provider_mcp_servers::router_endpoints(address);
        let setup = tokio::spawn(set_up(root, settings, router, claude));
        self.harness_setup = Some(tokio_util::task::AbortOnDropHandle::new(setup));
    }
}

#[cfg(test)]
#[path = "harness_setup_startup_test.rs"]
mod tests;
